//! Which Windows this is, by its build number, and what the app does
//! differently on one older than Windows 11.

use std::sync::OnceLock;

/// The first build of Windows 11.
const WINDOWS_11: u32 = 22_000;

/// The build a replay's `--windows-build` pretends.
static PRETENDED: OnceLock<u32> = OnceLock::new();

/// Makes [`windows_build`] answer `build` for the rest of this run, so a
/// replay can show the look of an older Windows. `main` calls it before
/// anything reads the build, and only for a replay.
pub fn pretend_windows_build(build: u32) {
    let _ = PRETENDED.set(build);
}

/// Whether this run pretends a Windows older than 11, whose fonts are then
/// taken as missing too.
pub fn pretends_older_windows() -> bool {
    PRETENDED.get().is_some_and(|build| !is_windows_11(*build))
}

/// This Windows' build number, such as 19045 for Windows 10 22H2. Read once,
/// with `RtlGetVersion`, which tells the truth where `GetVersionEx` answers
/// by the app's manifest. Should it ever fail, this counts as Windows 11.
pub fn windows_build() -> u32 {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    static BUILD: OnceLock<u32> = OnceLock::new();
    if let Some(build) = PRETENDED.get() {
        return *build;
    }
    *BUILD.get_or_init(|| {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: `version` is a live OSVERSIONINFOW with its size set, as
        // the call asks.
        match unsafe { RtlGetVersion(&mut version) }.is_ok() {
            true => version.dwBuildNumber,
            false => WINDOWS_11,
        }
    })
}

fn is_windows_11(build: u32) -> bool {
    build >= WINDOWS_11
}

/// Whether Windows blurs the desktop behind a window for the app:
/// `DWMWA_USE_HOSTBACKDROPBRUSH` came with Windows 11.
pub fn blurs_behind(build: u32) -> bool {
    is_windows_11(build)
}

/// Whether a window draws a line along its top edge. Windows 11 frames a
/// window with a drawn title bar on all four sides; before it the top has no
/// frame. A maximized window has no edge to show.
pub fn draws_top_line(build: u32, maximized: bool) -> bool {
    !is_windows_11(build) && !maximized
}

/// Whether the app id names a class for a notification's click (see
/// `toast_click`). Before Windows 11 a notification without one may not stay
/// in Action Center. Windows 11 keeps them without, so nothing changes there.
pub fn wants_activator(build: u32) -> bool {
    !is_windows_11(build)
}

/// The icon font of the caption buttons: Windows 11's, or on an older Windows
/// that hasn't got it the one it draws its own with. The four glyphs are at
/// the same code points, at the same size, in both.
pub fn caption_font(build: u32, has_fluent: bool) -> &'static str {
    match is_windows_11(build) || has_fluent {
        true => super::FLUENT_ICONS,
        false => super::MDL2_ICONS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS_10_22H2: u32 = 19_045;
    /// Windows 11's first release, and later ones.
    const ELEVENS: [u32; 4] = [22_000, 22_631, 26_100, 26_300];

    #[test]
    fn windows_tells_its_build() {
        assert!(windows_build() >= 10_240, "{}", windows_build());
        assert!(!pretends_older_windows());
    }

    /// Setup refuses a Windows older than 10 version 1903.
    #[test]
    fn the_installer_names_the_oldest_windows() {
        let script = include_str!("../../../../../installer/flumen.iss").replace('\r', "");
        assert!(script.contains("\nMinVersion=10.0.18362\n"));
    }

    #[test]
    fn windows_10_gets_the_line_the_older_icons_and_the_activator_and_no_blur() {
        let build = WINDOWS_10_22H2;
        assert!(!blurs_behind(build));
        assert!(draws_top_line(build, false));
        assert!(!draws_top_line(build, true), "none when maximized");
        assert!(wants_activator(build));
        assert_eq!(caption_font(build, false), "Segoe MDL2 Assets");
        assert_eq!(
            caption_font(build, true),
            "Segoe Fluent Icons",
            "a Windows 10 with the newer font installed uses it"
        );
        // The last build before Windows 11.
        assert!(!blurs_behind(21_999) && draws_top_line(21_999, false));
    }

    #[test]
    fn windows_11_keeps_everything_as_it_was() {
        for build in ELEVENS {
            assert!(blurs_behind(build), "{build}");
            assert!(!draws_top_line(build, false), "{build}");
            assert!(!draws_top_line(build, true), "{build}");
            assert!(!wants_activator(build), "{build}");
            for has_fluent in [true, false] {
                assert_eq!(caption_font(build, has_fluent), "Segoe Fluent Icons");
            }
        }
    }
}
