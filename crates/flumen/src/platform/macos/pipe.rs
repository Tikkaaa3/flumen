//! The way in for AI apps: a Unix socket that only this user's own programs
//! can use, for the bridge (`--mcp`) and the `flumen` command.
//!
//! - Nothing listens on the network.
//! - The socket is in a folder of the user's cache folder that no other
//!   account can open, and a program that runs as another account is let go
//!   before a byte is read. The client checks the same of this side.
//! - Each data folder has a socket of its own (`flumen_mcp`'s
//!   `mcp_pipe_name`), at a path that stays short however long the folder's
//!   is.
//! - A lock beside the socket says that somebody serves it. The system lets
//!   go of the lock when a process ends, however it ends, so the next Flumen
//!   can tell a socket that a crash left from one in use.
//! - While AI apps are off there is no socket, no thread and no open file.

use std::fs::{DirBuilder, File, Metadata, Permissions, TryLockError};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flumen_mcp::pipe::{Link, current_user, mcp_pipe_name, ready};

use super::instance::Writes;

/// How long one frame may take to arrive, or to be taken by the client,
/// before the client is let go, as on Windows. One client is served at a
/// time, so a stalled one would otherwise lock every other app out. The time
/// Flumen takes to answer isn't counted.
const FRAME_WAIT: Duration = Duration::from_secs(30);

/// How often, and how many times, a socket somebody deleted is made again
/// before AI apps are given up on until the next start.
const REMAKE_WAIT: Duration = Duration::from_millis(200);
const REMAKE_TRIES: usize = 25;

/// Serves AI apps until it is stopped or dropped.
pub struct PipeServer {
    /// Closing it ends whatever the thread waits for.
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

impl PipeServer {
    /// Starts to serve the programs that ask for `data_dir`. Each request
    /// calls `handler` on the server's thread, which sends its answer back.
    pub fn start(
        data_dir: &Path,
        handler: impl Fn(Vec<u8>) -> Vec<u8> + Send + 'static,
    ) -> Result<PipeServer, String> {
        let socket = PathBuf::from(mcp_pipe_name(data_dir));
        PipeServer::start_at(&socket, FRAME_WAIT, current_user(), handler)
            .map_err(|error| format!("AI apps can't reach Flumen: {error}"))
    }

    /// `user` is the account a client must run as.
    fn start_at(
        socket: &Path,
        frame_wait: Duration,
        user: u32,
        handler: impl Fn(Vec<u8>) -> Vec<u8> + Send + 'static,
    ) -> io::Result<PipeServer> {
        // Here, so that what is wrong is known at once.
        let place = Place::take(socket)?;
        let (stop, stopped) = UnixStream::pair()?;
        let thread = std::thread::Builder::new()
            .name("flumen-mcp-pipe".into())
            .spawn(move || serve(place, &stopped, frame_wait, user, handler))?;
        Ok(PipeServer {
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Whether it still serves AI apps.
    pub fn is_alive(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// A socket this process serves, and its lock. Dropping it deletes the
/// socket.
struct Place {
    listener: UnixListener,
    socket: PathBuf,
    /// Which file the socket is, to know it from one made in its place.
    file: (u64, u64),
    /// Hears the socket's folder change, which must stay open for it: once a
    /// cleaner deletes or moves the socket, no app can reach Flumen.
    changes: io::Result<Writes>,
    _folder: File,
    /// Last, so the lock is let go of once the socket is gone.
    _lock: File,
}

impl Place {
    fn take(socket: &Path) -> io::Result<Place> {
        let folder = socket.parent().ok_or(io::ErrorKind::InvalidInput)?;
        own_folder(folder)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(socket.with_extension("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "another Flumen serves this data folder",
                ));
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
        // Nobody else has the lock, so a socket that is here was left by a
        // Flumen that crashed.
        match std::fs::remove_file(socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(socket)?;
        std::fs::set_permissions(socket, Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let folder = File::open(folder)?;
        Ok(Place {
            file: which(&std::fs::symlink_metadata(socket)?),
            socket: socket.to_owned(),
            changes: Writes::to(
                &folder,
                libc::NOTE_WRITE | libc::NOTE_DELETE | libc::NOTE_RENAME,
            ),
            _folder: folder,
            listener,
            _lock: lock,
        })
    }

    /// Whether the socket is still where clients look for it.
    fn is_there(&self) -> bool {
        std::fs::symlink_metadata(&self.socket).is_ok_and(|found| which(&found) == self.file)
    }

    /// Makes the socket again after somebody deleted it. `None` once the
    /// server is stopped, or when it can't be made.
    fn again(self, stopped: &UnixStream) -> Option<Place> {
        let socket = self.socket.clone();
        drop(self);
        for _ in 0..REMAKE_TRIES {
            match Place::take(&socket) {
                Ok(place) => return Some(place),
                // Whoever deletes the folder may not be done with it.
                Err(_) if waited(stopped, REMAKE_WAIT) => {}
                Err(_) => return None,
            }
        }
        eprintln!("flumen: AI apps can't reach Flumen any more: its socket was deleted");
        None
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if self.is_there() {
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

fn which(file: &Metadata) -> (u64, u64) {
    (file.dev(), file.ino())
}

/// Makes the socket's folder, which only this user may open, or sees to it
/// that the one there is such a folder.
fn own_folder(folder: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let found = std::fs::symlink_metadata(folder)?;
    if !found.is_dir() || found.uid() != current_user() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} isn't a folder of this user's", folder.display()),
        ));
    }
    if found.mode() & 0o077 != 0 {
        std::fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Waits for `time`, and says whether the server runs on.
fn waited(stopped: &UnixStream, time: Duration) -> bool {
    let until = Some(Instant::now() + time);
    matches!(
        ready([(stopped.as_raw_fd(), libc::POLLIN)], until),
        Ok([false])
    )
}

fn serve(
    mut place: Place,
    stopped: &UnixStream,
    frame_wait: Duration,
    user: u32,
    handler: impl Fn(Vec<u8>) -> Vec<u8>,
) {
    loop {
        let changes = place.changes.as_ref().map_or(-1, AsRawFd::as_raw_fd);
        let heard = ready(
            [stopped.as_raw_fd(), changes, place.listener.as_raw_fd()].map(|fd| (fd, libc::POLLIN)),
            None,
        );
        let Ok([false, changed, _]) = heard else {
            return;
        };
        if changed {
            if let Ok(changes) = &place.changes {
                let _ = changes.wait();
            }
            if !place.is_there() {
                match place.again(stopped) {
                    Some(new) => place = new,
                    None => return,
                }
                continue;
            }
        }
        match place.listener.accept() {
            // One that isn't this user's is let go of, with nothing read.
            Ok((client, _)) => {
                if let Ok(client) = Link::new(client, user, Some(stopped)) {
                    answer(client, stopped, frame_wait, &handler);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            // Such as too many open files: not again at once.
            Err(_) => {
                waited(stopped, Duration::from_millis(100));
            }
        }
    }
}

/// Answers one client until it leaves, stalls, or the server stops.
fn answer(
    mut client: Link,
    stopped: &UnixStream,
    frame_wait: Duration,
    handler: impl Fn(Vec<u8>) -> Vec<u8>,
) {
    while let Ok(request) = client.receive(Instant::now() + frame_wait) {
        let reply = handler(request);
        if !waited(stopped, Duration::ZERO)
            || client.send(&reply, Instant::now() + frame_wait).is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flumen_mcp::pipe::PipeClient;

    use super::*;

    /// A folder of the test's own, for a socket and data folders, with a path
    /// short enough for the socket.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos();
            let dir = std::env::temp_dir().join(format!("fl-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn socket(&self) -> PathBuf {
            self.0.join("mcp/s")
        }

        fn serve(&self) -> PipeServer {
            self.serve_with(Duration::from_millis(300), |request| request)
        }

        fn serve_with(
            &self,
            frame_wait: Duration,
            handler: impl Fn(Vec<u8>) -> Vec<u8> + Send + 'static,
        ) -> PipeServer {
            PipeServer::start_at(&self.socket(), frame_wait, current_user(), handler)
                .expect("the server starts")
        }

        fn connect(&self) -> io::Result<PipeClient> {
            PipeClient::try_connect(self.socket().to_str().unwrap(), 0)
        }

        fn ask(&self, request: &[u8]) -> io::Result<Vec<u8>> {
            self.connect()?
                .round_trip_within(request.to_vec(), Duration::from_secs(10))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    #[test]
    fn frames_go_both_ways_and_a_stop_leaves_no_socket() {
        let dir = Scratch::new("echo");
        let server = dir.serve_with(FRAME_WAIT, |mut request| {
            request.extend_from_slice(b":ok");
            request
        });
        let mut client = UnixStream::connect(dir.socket()).unwrap();
        for message in [b"hello".as_slice(), b"a second request".as_slice()] {
            client
                .write_all(&(message.len() as u32).to_le_bytes())
                .unwrap();
            client.write_all(message).unwrap();
            let mut length = [0; 4];
            client.read_exact(&mut length).unwrap();
            let mut reply = vec![0; u32::from_le_bytes(length) as usize];
            client.read_exact(&mut reply).unwrap();
            assert_eq!(reply, [message, b":ok"].concat());
        }
        assert!(server.is_alive());
        // With the client still there, and long before its 30 seconds.
        let began = Instant::now();
        server.stop();
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(!dir.socket().exists());
        assert!(dir.connect().is_err());
        assert_eq!(client.read(&mut [0]).unwrap(), 0, "let go of");
    }

    #[test]
    fn a_slow_answer_is_not_a_stall() {
        let dir = Scratch::new("slow");
        let wait = Duration::from_millis(200);
        let _server = dir.serve_with(wait, move |request| {
            std::thread::sleep(wait * 5);
            request
        });
        // More than the socket holds, so both sides wait on each other.
        let big = vec![7; 1024 * 1024];
        assert!(dir.ask(&big).unwrap() == big);
    }

    #[test]
    fn a_client_that_never_takes_its_answer_is_let_go() {
        let dir = Scratch::new("untaken");
        let _server = dir.serve_with(Duration::from_millis(300), |_| vec![1; 1024 * 1024]);
        let mut stalled = UnixStream::connect(dir.socket()).unwrap();
        stalled.write_all(b"\x01\0\0\0x").unwrap();
        assert_eq!(dir.ask(b"y").unwrap().len(), 1024 * 1024);
        drop(stalled);
    }

    #[test]
    fn a_client_stalled_halfway_through_a_frame_is_let_go() {
        let dir = Scratch::new("stall");
        let _server = dir.serve();
        // Half a length, then nothing: a suspended bridge.
        let mut stalled = UnixStream::connect(dir.socket()).unwrap();
        stalled.write_all(&[5, 0]).unwrap();
        assert_eq!(dir.ask(b"hey").unwrap(), b"hey");
        assert_eq!(stalled.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn apps_that_ask_at_once_each_get_their_own_answer() {
        let dir = Scratch::new("many");
        let _server = dir.serve_with(FRAME_WAIT, |request| {
            std::thread::sleep(Duration::from_millis(20));
            request
        });
        std::thread::scope(|scope| {
            for n in 0..8u8 {
                let dir = &dir;
                scope.spawn(move || assert_eq!(dir.ask(&[n; 9]).unwrap(), [n; 9]));
            }
        });
    }

    #[test]
    fn only_this_user_can_open_the_socket_and_its_folder() {
        let dir = Scratch::new("mode");
        let folder = dir.0.join("mcp");
        // One that everybody may open is closed to them.
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, Permissions::from_mode(0o777)).unwrap();
        let server = dir.serve();
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&dir.socket()), 0o600);
        assert_eq!(mode(&folder.join("s.lock")), 0o600);
        drop(server);

        // A link in the folder's place could lead to anybody's.
        std::fs::rename(&folder, dir.0.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(dir.0.join("elsewhere"), &folder).unwrap();
        let refused = PipeServer::start_at(&dir.socket(), FRAME_WAIT, current_user(), |r| r);
        assert_eq!(
            refused.err().map(|error| error.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );

        // And where the app itself puts it.
        let data = Scratch::new("mode-data");
        let socket = PathBuf::from(mcp_pipe_name(&data.0));
        let server = PipeServer::start(&data.0, |request| request).unwrap();
        assert_eq!(mode(socket.parent().unwrap()), 0o700);
        assert_eq!(mode(&socket), 0o600);
        drop(server);
        let _ = std::fs::remove_file(socket.with_extension("lock"));
    }

    #[test]
    fn a_client_of_another_account_gets_no_answer() {
        let dir = Scratch::new("account");
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let server = PipeServer::start_at(
            &dir.socket(),
            FRAME_WAIT,
            current_user() + 1,
            move |request| {
                count.fetch_add(1, Ordering::SeqCst);
                request
            },
        )
        .unwrap();
        for _ in 0..3 {
            assert!(dir.ask(b"hey").is_err());
        }
        assert!(server.is_alive(), "it goes on for its own user");
        assert_eq!(asked.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_socket_a_crash_left_doesnt_stop_the_next_start() {
        let dir = Scratch::new("crash");
        std::fs::create_dir(dir.0.join("mcp")).unwrap();
        // What a process that was killed leaves: a socket nobody serves, and
        // a lock nobody holds.
        drop(UnixListener::bind(dir.socket()).unwrap());
        std::fs::write(dir.0.join("mcp/s.lock"), b"").unwrap();
        assert_eq!(
            dir.connect().err().map(|error| error.kind()),
            Some(io::ErrorKind::ConnectionRefused)
        );
        let _server = dir.serve();
        assert_eq!(dir.ask(b"hey").unwrap(), b"hey");
    }

    #[test]
    fn a_second_flumen_never_takes_a_socket_in_use() {
        let dir = Scratch::new("second");
        let first = dir.serve();
        let second = PipeServer::start_at(&dir.socket(), FRAME_WAIT, current_user(), |_| {
            b"the second".to_vec()
        });
        assert_eq!(
            second.err().map(|error| error.kind()),
            Some(io::ErrorKind::AddrInUse)
        );
        assert_eq!(dir.ask(b"hey").unwrap(), b"hey");
        drop(first);
        let _second = dir.serve();
        assert_eq!(dir.ask(b"hey").unwrap(), b"hey");
    }

    #[test]
    fn two_data_folders_dont_reach_each_other_however_long_their_paths() {
        let root = Scratch::new("two");
        // Only their last letters differ, far past what a socket's path holds.
        let deep = root.0.join("a long folder name/".repeat(20));
        let folders = ["notes a", "notes b"].map(|name| deep.join(name));
        for folder in &folders {
            std::fs::create_dir_all(folder).unwrap();
        }
        let ask = |folder: &Path| {
            PipeClient::try_connect(&mcp_pipe_name(folder), 0)?
                .round_trip_within(b"who?".to_vec(), Duration::from_secs(10))
        };
        let serve = |folder: &Path, name: &'static [u8]| {
            PipeServer::start(folder, move |_| name.to_vec()).unwrap()
        };
        let first = serve(&folders[0], b"a");
        assert!(ask(&folders[1]).is_err(), "only a is served");
        let second = serve(&folders[1], b"b");
        assert_eq!(ask(&folders[0]).unwrap(), b"a");
        assert_eq!(ask(&folders[1]).unwrap(), b"b");
        first.stop();
        assert!(ask(&folders[0]).is_err(), "a is closed");
        assert_eq!(ask(&folders[1]).unwrap(), b"b");
        second.stop();
        for folder in &folders {
            let socket = PathBuf::from(mcp_pipe_name(folder));
            let _ = std::fs::remove_file(socket.with_extension("lock"));
        }
    }

    #[test]
    fn a_deleted_socket_is_made_again() {
        let dir = Scratch::new("cleaned");
        let server = dir.serve();
        let comes_back = |what: &str| {
            let give_up = Instant::now() + Duration::from_secs(10);
            while !dir.ask(b"hey").is_ok_and(|reply| reply == b"hey") {
                assert!(Instant::now() < give_up, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        std::fs::remove_file(dir.socket()).unwrap();
        comes_back("the socket alone");
        // A cleaner may need another go, as the socket comes back meanwhile.
        let folder = dir.0.join("mcp");
        for _ in 0..50 {
            if std::fs::remove_dir_all(&folder).is_ok() {
                break;
            }
        }
        comes_back("its whole folder");
        assert_eq!(mode(&folder), 0o700);
        std::fs::rename(&folder, dir.0.join("trash")).unwrap();
        comes_back("its folder, moved away");
        // Other files there are none of its business.
        std::fs::write(folder.join("other"), b"").unwrap();
        std::fs::remove_file(folder.join("other")).unwrap();
        assert_eq!(dir.ask(b"hey").unwrap(), b"hey");
        server.stop();
        assert!(!dir.socket().exists());
    }
}
