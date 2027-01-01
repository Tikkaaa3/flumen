//! What the AI apps' part says about the system it runs on, in a Mac's
//! words. Windows' file beside it says the same things in its own.

use crate::i18n::tx;

/// Under the main switch while it is on.
pub const REACHABLE: &str =
    tx("AI apps on this Mac can reach Flumen. What they read goes to their own service.");

/// Under the Apps heading.
pub const APPS_FOUND: &str =
    tx("Found on this Mac. Connect adds Flumen to an app and leaves its other settings alone.");

/// In place of the apps when none is installed.
pub const NO_APPS: &str = tx(
    "No AI apps found on this Mac yet. Flumen works with Claude Code, the Claude app, Codex, Antigravity, Gemini CLI, OpenCode, Pi, Cursor, Windsurf and VS Code Copilot.",
);

/// On a connected app's row once the app is gone.
pub const APP_GONE: &str = tx("Not found on this Mac any more");

/// A way an app runs, in lists such as "terminal app and Mac app". Some
/// languages say "app for PC" where English says "desktop app".
pub const DESKTOP_APP: &str = tx("Mac app");

/// After connecting the Claude desktop app, which reads its settings only
/// when it starts. Closing its window doesn't end it.
pub const RESTART_CLAUDE: &str =
    tx("Quit the Claude app (⌘Q) and reopen it to use Flumen in Chat.");

/// After Connect all, when the Claude desktop app was one of `apps`.
pub fn connected_with_claude(apps: &str) -> String {
    trf!(
        "Connected {apps}. Restart those apps (or open a new thread) to use Flumen. Quit the Claude app (⌘Q) and reopen it to use Flumen in Chat.",
        apps = apps
    )
}

/// When this Flumen runs from a disk image, or from where macOS opens a
/// download. Windows has an installer, so it has no such text.
pub const WONT_STAY: &str = tx(
    "AI apps open Flumen from where it is now, and this copy won’t stay there. Move Flumen to the Applications folder, open it from there, then connect again.",
);

// What follows is for AI apps, which Flumen talks to in English.

/// The computer, as the tools name it.
pub const THIS_COMPUTER: &str = "this Mac";

/// Why a picture on a shared folder of another computer, or a device, isn't
/// taken.
pub const NETWORK_PATH: &str =
    "network and device paths aren't allowed; copy the image to this Mac first";

/// A full path of a picture, as an example.
pub const PICTURE: &str = "/Users/you/Pictures/shot.png";

/// A full path of a text file, as an example.
pub const TEXT_FILE: &str = "/Users/you/Documents/plan.md";

/// A preference, as an example.
pub const PREFERENCE: &str = "Use zsh, not bash.";

#[cfg(test)]
mod tests {
    use super::*;

    /// The texts Settings shows are checked in every language by
    /// `a_text_a_mac_shows_names_no_windows`. These have only English.
    #[test]
    fn ai_apps_are_told_of_a_mac() {
        for text in [THIS_COMPUTER, NETWORK_PATH, PICTURE, TEXT_FILE, PREFERENCE] {
            for word in ["PC", "Windows", "PowerShell", "C:", "\\"] {
                assert!(!text.contains(word), "{text}");
            }
        }
        assert!(NETWORK_PATH.contains(THIS_COMPUTER));
    }
}
