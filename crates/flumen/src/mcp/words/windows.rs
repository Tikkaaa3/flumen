//! What the AI apps' part says about the system it runs on, in Windows'
//! words. `macos.rs` beside it says the same things in a Mac's.

use crate::i18n::tx;

/// Under the main switch while it is on.
pub const REACHABLE: &str =
    tx("AI apps on this PC can reach Flumen. What they read goes to their own service.");

/// Under the Apps heading.
pub const APPS_FOUND: &str =
    tx("Found on this PC. Connect adds Flumen to an app and leaves its other settings alone.");

/// In place of the apps when none is installed.
pub const NO_APPS: &str = tx(
    "No AI apps found on this PC yet. Flumen works with Claude Code, the Claude app, Codex, Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf and VS Code Copilot.",
);

/// On a connected app's row once the app is gone.
pub const APP_GONE: &str = tx("Not found on this PC any more");

/// A way an app runs, in lists such as "terminal app and desktop app".
pub const DESKTOP_APP: &str = tx("desktop app");

/// After connecting the Claude desktop app, which reads its settings only
/// when it starts.
pub const RESTART_CLAUDE: &str =
    tx("Quit the Claude app from the tray and reopen it to use Flumen in Chat.");

/// After Connect all, when the Claude desktop app was one of `apps`.
pub fn connected_with_claude(apps: &str) -> String {
    trf!(
        "Connected {apps}. Restart those apps (or open a new thread) to use Flumen. Quit the Claude app from the tray and reopen it to use Flumen in Chat.",
        apps = apps
    )
}

// What follows is for AI apps, which Flumen talks to in English.

/// The computer, as the tools name it.
pub const THIS_COMPUTER: &str = "this PC";

/// Why a picture on a network path, or a device, isn't taken.
pub const NETWORK_PATH: &str =
    "network and device paths aren't allowed; copy the image to this PC first";

/// A full path of a picture, as an example.
pub const PICTURE: &str = r"C:\Users\you\Pictures\shot.png";

/// A full path of a text file, as an example.
pub const TEXT_FILE: &str = r"C:\Users\you\Documents\plan.md";

/// A preference, as an example.
pub const PREFERENCE: &str = "Use PowerShell, not bash.";
