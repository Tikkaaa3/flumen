//! The files a Mac gives Flumen: those picked for it with **Open With** in
//! Finder, or dropped on its icon. They come as a call, never on the command
//! line, and to the Flumen that runs already if there is one.

use std::path::PathBuf;

use objc2_foundation::{NSString, NSURL};

use super::dialogs::path_of;

/// Sends each call's files to `files`. Call it before the app runs: the files
/// it is started with come before its first window does.
pub fn hear_files(app: &gpui::Application, files: async_channel::Sender<Vec<PathBuf>>) {
    app.on_open_urls(move |urls| {
        let paths: Vec<PathBuf> = urls.iter().filter_map(|url| file_path(url)).collect();
        if !paths.is_empty() {
            let _ = files.try_send(paths);
        }
    });
}

fn file_path(url: &str) -> Option<PathBuf> {
    path_of(&*NSURL::URLWithString(&NSString::from_str(url))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_address_becomes_its_path() {
        let path = |url| file_path(url).map(|path| path.to_string_lossy().into_owned());
        assert_eq!(
            path("file:///Users/me/My%20notes/100%25%20%C3%BC%23%3F.pdf").as_deref(),
            Some("/Users/me/My notes/100% \u{fc}#?.pdf")
        );
        assert_eq!(
            path("file:///Users/me/Notes/").as_deref(),
            Some("/Users/me/Notes")
        );
        for other in ["https://flumennote.app/a.pdf", "flumen:open", "", "a b"] {
            assert_eq!(path(other), None, "{other:?}");
        }
    }

    /// The `Info.plist` of `Flumen.app`.
    const APP: &str = include_str!("../../../../../installer/mac/Info.plist");

    /// The array under `key` in it.
    fn array(key: &str) -> &'static str {
        let (_, rest) = APP
            .split_once(&format!("<key>{key}</key>\n\t<array>"))
            .unwrap();
        rest.split_once("\n\t</array>").unwrap().0
    }

    #[test]
    fn the_app_never_takes_a_kind_of_file_from_another() {
        let kinds = array("CFBundleDocumentTypes");
        let count = |text: &str| kinds.matches(text).count();
        assert_eq!(count("<dict>"), 3);
        assert_eq!(count("<string>Alternate</string>"), 3);
        // A claim on Markdown itself would win over TextEdit's on plain text.
        assert_eq!(count("markdown"), 0);
        assert_eq!(count("<string>public.plain-text</string>"), 1);
    }

    #[test]
    fn the_app_names_each_of_its_languages_to_macos() {
        let mut named: Vec<String> = array("CFBundleLocalizations")
            .split("<string>")
            .skip(1)
            .map(|rest| rest.split_once('<').unwrap().0.to_owned())
            .collect();
        named.sort();
        let locales = concat!(env!("CARGO_MANIFEST_DIR"), "/locales");
        let mut spoken: Vec<String> = std::fs::read_dir(locales)
            .unwrap()
            .filter_map(|file| {
                let name = file.unwrap().file_name().into_string().unwrap();
                name.strip_suffix(".po").map(str::to_owned)
            })
            .chain(["en".to_owned()])
            .collect();
        spoken.sort();
        assert_eq!(named, spoken);
    }
}
