//! The Mac side of the bridge. AI apps can't reach Flumen on a Mac yet, so
//! nothing here connects or starts anything, and each call says so.

use std::io;
use std::path::Path;
use std::time::Duration;

/// Maximum IPC frame size (16 MiB, as on Windows).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// How long a call waits for Flumen's answer before it says Flumen seems
/// stuck, as on Windows.
pub const ANSWER_WAIT: Duration = Duration::from_secs(300);

fn not_yet<T>() -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "AI apps can't reach Flumen on a Mac yet",
    ))
}

/// The folder's full path, which names it in messages.
pub fn mcp_pipe_name(data_dir: &Path) -> String {
    std::fs::canonicalize(data_dir)
        .or_else(|_| std::path::absolute(data_dir))
        .unwrap_or_else(|_| data_dir.to_owned())
        .to_string_lossy()
        .into_owned()
}

/// A connection to a running Flumen. None is ever made.
pub struct PipeClient(());

impl PipeClient {
    pub fn try_connect(_pipe_name: &str, _busy_wait_ms: u32) -> io::Result<PipeClient> {
        not_yet()
    }

    pub fn wait_and_connect(_pipe_name: &str, _timeout: Duration) -> io::Result<PipeClient> {
        not_yet()
    }

    pub fn round_trip(&mut self, _request: &[u8]) -> io::Result<Vec<u8>> {
        not_yet()
    }

    pub fn round_trip_within(self, _request: Vec<u8>, _timeout: Duration) -> io::Result<Vec<u8>> {
        not_yet()
    }
}

pub fn spawn_flumen_in_tray(_flumen: &Path, _data_dir: &Path) -> io::Result<()> {
    not_yet()
}

/// macOS ends a process without asking a window of it first.
pub fn quit_when_asked() {}

/// The names of this process's parents, nearest first, tell which AI app
/// started the bridge. None is known on a Mac.
pub fn parent_process_names() -> Vec<String> {
    Vec::new()
}
