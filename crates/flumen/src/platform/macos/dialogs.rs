//! The system's own dialogs. Each is a sheet on Flumen's window, so the
//! window waits while it is open, or stands alone while the window is
//! closed. It starts in the folder the person last used it in, as in other
//! Mac apps, whatever folder the app names. None runs a loop of its own:
//! the answer comes over a channel (see `quit.rs` for why).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use async_channel::{Receiver, RecvError};
use block2::RcBlock;
use gpui::{App, PathPromptOptions, Window};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationPolicy, NSAutoresizingMaskOptions,
    NSGridCellPlacement, NSGridRowAlignment, NSGridView, NSModalResponse, NSModalResponseOK,
    NSOpenPanel, NSOpenSavePanelDelegate, NSPopUpButton, NSSavePanel, NSTextField, NSView,
    NSWindow,
};
use objc2_foundation::{
    NSArray, NSObject, NSObjectProtocol, NSOperationQueue, NSPoint, NSRect, NSSize, NSString,
    NSURL, NSURLIsAliasFileKey, NSURLIsPackageKey,
};
use unicode_normalization::UnicodeNormalization;

use super::Hwnd;
use crate::i18n::tr;
use crate::platform::shared::Saved;
use crate::platform::{FileKind, SaveAsk, SaveKind};

/// What a dialog answers, or why it didn't open.
type Answer<T> = Receiver<Result<T, String>>;

/// The reason given when the system makes no dialog.
const NO_DIALOG: &str = "macOS didn\u{2019}t make the dialog";

/// The room around the choices under a save dialog's folder.
const MARGIN: f64 = 16.;

thread_local! {
    /// A dialog was asked for and has no answer yet.
    static ASKED: Cell<bool> = const { Cell::new(false) };
    /// The dialog on the screen.
    static SHOWN: RefCell<Option<Retained<NSSavePanel>>> = const { RefCell::new(None) };
}

/// Whether a dialog is open or about to be. The window behind it takes
/// nothing then, from the menu bar either.
pub(super) fn is_open() -> bool {
    ASKED.get()
}

/// Closes the open dialog, as its Cancel does.
pub(super) fn cancel_open() {
    if let Some(panel) = SHOWN.take() {
        // SAFETY: it takes any sender, none here.
        unsafe { panel.cancel(None) };
    }
}

/// Shows the open dialog over `owner`, where only files of `kinds` can be
/// picked, and many at once.
pub fn pick_files(owner: Option<Hwnd>, kinds: &'static [FileKind]) -> Answer<Vec<PathBuf>> {
    let only = kinds.iter().flat_map(|(_, patterns)| extensions(patterns));
    let picks = Picks {
        files: true,
        folders: false,
        many: true,
        button: None,
        only: only.collect(),
    };
    ask(owner, Vec::new, move |main| open_panel(picks, main))
}

/// Shows the open dialog over `owner` for one folder.
pub fn pick_folder(owner: Option<Hwnd>) -> Answer<Option<PathBuf>> {
    let picks = Picks {
        files: false,
        folders: true,
        many: false,
        button: None,
        only: Vec::new(),
    };
    ask(
        owner,
        || None,
        move |main| {
            let ready = open_panel(picks, main)?;
            Some(ready.map(|paths| paths.into_iter().next()))
        },
    )
}

/// Shows the save dialog over `owner`, with a choice of its kinds under the
/// folder when there is more than one.
pub fn save_file(owner: Option<Hwnd>, ask_for: SaveAsk) -> Answer<Option<Saved>> {
    ask(owner, || None, move |main| save_panel(ask_for, main))
}

/// The open dialog for `options`, where only files with one of the
/// extensions in `only` can be picked.
pub fn prompt_for_paths(
    options: PathPromptOptions,
    only: &[&'static str],
    window: &Window,
    _: &App,
) -> impl Future<Output = Result<Result<Option<Vec<PathBuf>>, String>, RecvError>> + use<> {
    let picks = Picks {
        files: options.files,
        folders: options.directories,
        many: options.multiple,
        button: options.prompt.map(|text| text.to_string()),
        only: only.to_vec(),
    };
    let answer = ask(
        Hwnd::try_of(window),
        || None,
        move |main| Some(open_panel(picks, main)?.map(Some)),
    );
    async move { answer.recv().await }
}

/// The save dialog for a file that starts out as `name` and keeps its
/// extension.
pub fn prompt_for_new_path(
    _: &Path,
    name: &str,
    window: &Window,
    _: &App,
) -> impl Future<Output = Result<Result<Option<PathBuf>, String>, RecvError>> + use<> {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem.to_owned(), extension.to_owned()),
        None => (name.to_owned(), String::new()),
    };
    let answer = ask(
        Hwnd::try_of(window),
        || None,
        move |main| {
            let panel = new_save_panel(&stem, &extension, main)?;
            Some(Ready {
                read: Box::new({
                    let panel = panel.clone();
                    move || saved_path(&panel)
                }),
                panel,
            })
        },
    );
    async move { answer.recv().await }
}

/// A dialog to show, and what reads the answer once the person agreed.
struct Ready<T> {
    panel: Retained<NSSavePanel>,
    read: Box<dyn FnOnce() -> T>,
}

impl<T: 'static> Ready<T> {
    fn map<U>(self, to: impl FnOnce(T) -> U + 'static) -> Ready<U> {
        let read = self.read;
        Ready {
            panel: self.panel,
            read: Box::new(move || to(read())),
        }
    }
}

/// Makes a dialog and shows it once this turn of the main thread is over:
/// AppKit tells the window about it at once, and GPUI may be busy with that
/// window now. `none` is the answer of a dialog closed without a pick, and
/// of one asked for while another is open.
fn ask<T: 'static>(
    owner: Option<Hwnd>,
    none: fn() -> T,
    make: impl FnOnce(MainThreadMarker) -> Option<Ready<T>> + 'static,
) -> Answer<T> {
    let (send, answer) = async_channel::bounded(1);
    if ASKED.replace(true) {
        let _ = send.try_send(Ok(none()));
        return answer;
    }
    let asked = Cell::new(Some((make, send)));
    let later = RcBlock::new(move || {
        let (Some((make, send)), Some(main)) = (asked.take(), MainThreadMarker::new()) else {
            return;
        };
        let Some(Ready { panel, read }) = make(main) else {
            ASKED.set(false);
            let _ = send.try_send(Err(NO_DIALOG.into()));
            return;
        };
        let read = Cell::new(Some(read));
        let done = RcBlock::new(move |response: NSModalResponse| {
            let Some(read) = read.take() else {
                return;
            };
            SHOWN.take();
            ASKED.set(false);
            let picked = match response == NSModalResponseOK {
                true => read(),
                false => none(),
            };
            let _ = send.try_send(Ok(picked));
        });
        // Quitting works with a dialog open, as in other Mac apps.
        panel.setPreventsApplicationTerminationWhenModal(false);
        SHOWN.set(Some(panel.clone()));
        match owner.and_then(|owner| sheet_window(owner, main)) {
            Some(window) => panel.beginSheetModalForWindow_completionHandler(&window, &done),
            None => panel.beginWithCompletionHandler(&done),
        }
    });
    // SAFETY: the main queue runs the block on the main thread, where it
    // was made.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&later) };
    answer
}

/// The window a dialog hangs on, if it can be seen.
fn sheet_window(owner: Hwnd, main: MainThreadMarker) -> Option<Retained<NSWindow>> {
    owner
        .window(&NSApplication::sharedApplication(main))
        .filter(|window| window.isVisible())
}

/// What an open dialog lets the person pick.
struct Picks {
    files: bool,
    folders: bool,
    many: bool,
    /// What the button says, if not Open.
    button: Option<String>,
    /// The extensions of the files, or none for every file.
    only: Vec<&'static str>,
}

fn open_panel(picks: Picks, main: MainThreadMarker) -> Option<Ready<Vec<PathBuf>>> {
    // SAFETY: gives a panel, or nothing where the system can't make one,
    // which the binding's own call doesn't expect.
    let panel: Option<Retained<NSOpenPanel>> = unsafe { msg_send![class!(NSOpenPanel), openPanel] };
    let panel = panel?;
    panel.setCanChooseFiles(picks.files);
    panel.setCanChooseDirectories(picks.folders);
    panel.setAllowsMultipleSelection(picks.many);
    panel.setCanCreateDirectories(picks.folders);
    if let Some(button) = picks.button {
        panel.setPrompt(Some(&NSString::from_str(&button)));
    }
    let helper = Helper::new(picks.only, None, main);
    // SAFETY: the helper lives until the dialog has answered, in `read`.
    unsafe { panel.setDelegate(Some(ProtocolObject::from_ref(&*helper))) };
    let shown = panel.clone();
    Some(Ready {
        panel: panel.into_super(),
        read: Box::new(move || {
            let _helper = helper;
            let urls = shown.URLs();
            urls.iter().filter_map(|url| path_of(&url)).collect()
        }),
    })
}

fn save_panel(ask_for: SaveAsk, main: MainThreadMarker) -> Option<Ready<Option<Saved>>> {
    let first = ask_for.kinds.first().map_or("", |kind| kind.extension);
    let panel = new_save_panel(&ask_for.name, first, main)?;
    panel.setTitle(Some(&NSString::from_str(tr(ask_for.title))));
    let choices = Choices::new(&panel, ask_for, main);
    let helper = Helper::new(Vec::new(), Some(choices), main);
    helper.show_choices(main);
    let shown = panel.clone();
    Some(Ready {
        panel,
        read: Box::new(move || {
            let (kind, backdrop) = helper.ivars().choices.as_ref()?.picked();
            Some(Saved {
                path: saved_path(&shown)?,
                kind,
                backdrop,
            })
        }),
    })
}

fn new_save_panel(
    stem: &str,
    extension: &str,
    _: MainThreadMarker,
) -> Option<Retained<NSSavePanel>> {
    // SAFETY: as in `open_panel`.
    let panel: Option<Retained<NSSavePanel>> = unsafe { msg_send![class!(NSSavePanel), savePanel] };
    let panel = panel?;
    panel.setCanCreateDirectories(true);
    panel.setShowsTagField(false);
    // The name shows with its extension, and keeps it.
    panel.setExtensionHidden(false);
    panel.setCanSelectHiddenExtension(false);
    let name = match extension {
        "" => stem.to_owned(),
        _ => {
            save_as(&panel, extension);
            format!("{stem}.{extension}")
        }
    };
    panel.setNameFieldStringValue(&NSString::from_str(&name));
    Some(panel)
}

/// Has the dialog make files of `extension` only. An open dialog changes the
/// end of the name to it, whatever the person typed before.
fn save_as(panel: &NSSavePanel, extension: &str) {
    let Some(class) = AnyClass::get(c"UTType") else {
        return;
    };
    // SAFETY: `UTType` gives one of itself or nothing for an extension, and
    // the panel takes a list of them.
    unsafe {
        let kind: Option<Retained<AnyObject>> =
            msg_send![class, typeWithFilenameExtension: &*NSString::from_str(extension)];
        if let Some(kind) = kind {
            let kinds = NSArray::from_retained_slice(&[kind]);
            let _: () = msg_send![panel, setAllowedContentTypes: &*kinds];
        }
    }
}

/// The path picked in a save dialog. A Mac can hand `é` over as two
/// characters. The new file gets the one every system writes, so its name
/// reads the same on all of them.
fn saved_path(panel: &NSSavePanel) -> Option<PathBuf> {
    let path = path_of(&*panel.URL()?)?;
    Some(match path.file_name().and_then(|name| name.to_str()) {
        Some(name) => path.with_file_name(name.nfc().collect::<String>()),
        None => path,
    })
}

/// The path of a file's address, and nothing for any other.
pub(super) fn path_of(url: &NSURL) -> Option<PathBuf> {
    url.isFileURL()
        .then(|| url.path())?
        .map(|path| PathBuf::from(path.to_string()))
}

/// The extensions in a list of patterns such as `*.png;*.jpg`.
fn extensions(patterns: &'static str) -> impl Iterator<Item = &'static str> {
    patterns
        .split(';')
        .filter_map(|pattern| pattern.strip_prefix("*."))
}

/// The choices under a save dialog's folder: the kind of file, and what a
/// picture is drawn on.
struct Choices {
    panel: Retained<NSSavePanel>,
    kinds: Vec<SaveKind>,
    kind: Option<Retained<NSPopUpButton>>,
    backdrop: Option<Retained<NSPopUpButton>>,
}

impl Choices {
    fn new(panel: &Retained<NSSavePanel>, ask_for: SaveAsk, main: MainThreadMarker) -> Choices {
        let names = ask_for.kinds.iter().map(|kind| tr(kind.name));
        let pictures = ask_for.kinds.iter().any(|kind| kind.backdrop);
        Choices {
            panel: panel.clone(),
            kind: (ask_for.kinds.len() > 1).then(|| popup(names, main)),
            backdrop: (pictures && !ask_for.backdrops.is_empty())
                .then(|| popup(ask_for.backdrops.iter().copied(), main)),
            kinds: ask_for.kinds,
        }
    }

    /// The kind and the background picked, counted from 0.
    fn picked(&self) -> (usize, usize) {
        let [kind, backdrop] = [&self.kind, &self.backdrop].map(|list| {
            let at = list.as_ref().map(|list| list.indexOfSelectedItem());
            at.and_then(|at| usize::try_from(at).ok()).unwrap_or(0)
        });
        (kind, backdrop)
    }

    /// Follows the kind picked. Only a picture has a background to pick.
    fn follow(&self) {
        let Some(kind) = self.kinds.get(self.picked().0) else {
            return;
        };
        save_as(&self.panel, kind.extension);
        if let Some(backdrop) = &self.backdrop {
            backdrop.setEnabled(kind.backdrop);
        }
    }
}

fn popup(
    names: impl Iterator<Item = &'static str>,
    main: MainThreadMarker,
) -> Retained<NSPopUpButton> {
    let list =
        NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(main), NSRect::ZERO, false);
    for name in names {
        list.addItemWithTitle(&NSString::from_str(name));
    }
    list
}

struct Asks {
    /// The extensions an open dialog lets the person pick.
    only: Vec<&'static str>,
    choices: Option<Choices>,
}

define_class!(
    // SAFETY: an `NSObject` has no rules for its subclasses, and this one
    // has nothing to do when it goes.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FlumenDialogHelper"]
    #[ivars = Asks]
    struct Helper;

    unsafe impl NSObjectProtocol for Helper {}

    unsafe impl NSOpenSavePanelDelegate for Helper {
        #[unsafe(method(panel:shouldEnableURL:))]
        fn should_enable(&self, _: &AnyObject, url: &NSURL) -> bool {
            can_pick(url, &self.ivars().only)
        }
    }

    impl Helper {
        #[unsafe(method(kindPicked:))]
        fn kind_picked(&self, _: Option<&AnyObject>) {
            if let Some(choices) = &self.ivars().choices {
                choices.follow();
            }
        }
    }
);

impl Helper {
    fn new(
        only: Vec<&'static str>,
        choices: Option<Choices>,
        main: MainThreadMarker,
    ) -> Retained<Helper> {
        let this = Helper::alloc(main).set_ivars(Asks { only, choices });
        // SAFETY: `NSObject`'s own `init`.
        unsafe { msg_send![super(this), init] }
    }

    /// Puts the choices under the dialog's folder, each with its label.
    fn show_choices(&self, main: MainThreadMarker) {
        let Some(choices) = &self.ivars().choices else {
            return;
        };
        let labels = [tr("Format:"), tr("Background:")];
        let lists = [&choices.kind, &choices.backdrop];
        let rows: Vec<Retained<NSArray<NSView>>> = labels
            .into_iter()
            .zip(lists)
            .filter_map(|(name, list)| {
                let list = list.clone()?;
                let name = NSString::from_str(name);
                let label = NSTextField::labelWithString(&name, main);
                // SAFETY: every view takes a name for VoiceOver.
                let _: () = unsafe { msg_send![&*list, setAccessibilityLabel: &*name] };
                Some(NSArray::from_retained_slice(&[
                    label.into_super().into_super(),
                    list.into_super().into_super().into_super(),
                ]))
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        if let Some(kind) = &choices.kind {
            // SAFETY: the method takes the list as its sender, and the
            // helper lives until the dialog has answered.
            unsafe {
                kind.setTarget(Some(self));
                kind.setAction(Some(sel!(kindPicked:)));
            }
        }
        let grid = NSGridView::gridViewWithViews(&NSArray::from_retained_slice(&rows), main);
        grid.setRowAlignment(NSGridRowAlignment::FirstBaseline);
        grid.setRowSpacing(8.);
        grid.setColumnSpacing(8.);
        grid.columnAtIndex(0)
            .setXPlacement(NSGridCellPlacement::Trailing);
        let size = grid.fittingSize();
        let around = NSSize::new(size.width + 2. * MARGIN, size.height + 2. * MARGIN);
        let view = NSView::initWithFrame(NSView::alloc(main), NSRect::new(NSPoint::ZERO, around));
        grid.setTranslatesAutoresizingMaskIntoConstraints(true);
        grid.setFrame(NSRect::new(NSPoint::new(MARGIN, MARGIN), size));
        grid.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewMinXMargin | NSAutoresizingMaskOptions::ViewMaxXMargin,
        );
        view.addSubview(&grid);
        choices.panel.setAccessoryView(Some(&view));
    }
}

/// Whether an open dialog lets the person pick or enter what is at `url`:
/// a folder, a file with one of the extensions `only`, and an alias, which
/// the dialog follows. An app or another folder that looks like a file is
/// neither.
fn can_pick(url: &NSURL, only: &[&str]) -> bool {
    if only.is_empty() {
        return true;
    }
    let extension = url.pathExtension().map(|text| text.to_string());
    let extension = extension.unwrap_or_default();
    if url.hasDirectoryPath() {
        return extension.is_empty() || !is(url, |keys| keys.package);
    }
    only.iter().any(|one| one.eq_ignore_ascii_case(&extension)) || is(url, |keys| keys.alias)
}

struct Keys {
    package: &'static NSString,
    alias: &'static NSString,
}

/// What the system says about the file at `url` for one of its yes or no
/// questions.
fn is(url: &NSURL, key: fn(&Keys) -> &'static NSString) -> bool {
    // SAFETY: both are constants of the system.
    let keys = unsafe {
        Keys {
            package: NSURLIsPackageKey,
            alias: NSURLIsAliasFileKey,
        }
    };
    let mut value: Option<Retained<AnyObject>> = None;
    // SAFETY: the key's value is a number, or nothing.
    let read = unsafe { url.getResourceValue_forKey_error(&mut value, key(&keys)) };
    read.is_ok()
        && value.is_some_and(|value| {
            // SAFETY: a number answers this.
            unsafe { msg_send![&*value, boolValue] }
        })
}

/// A box with an error's words that waits for OK, for a launch that can't
/// go on. It is the only window the app shows then.
pub fn show_fatal_error(title: &str, message: &str) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let alert = NSAlert::new(main);
    alert.setAlertStyle(NSAlertStyle::Critical);
    // A Mac's box has no title. Its first words are in bold.
    let (head, rest) = message.split_once("\n\n").unwrap_or((title, message));
    alert.setMessageText(&NSString::from_str(head));
    alert.setInformativeText(&NSString::from_str(rest));
    #[expect(
        deprecated,
        reason = "the newer call only asks, and is ignored while another app is in front"
    )]
    app.activateIgnoringOtherApps(true);
    alert.runModal();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_open_dialog_offers_only_what_flumen_opens() {
        let dir = std::env::temp_dir().join(format!("flumen-dialogs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Some.app")).unwrap();
        std::fs::create_dir_all(dir.join("Notes 2.0")).unwrap();
        for name in ["a.md", "B.PNG", "c.zip", "d"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let only = extensions("*.md;*.png").collect::<Vec<_>>();
        assert_eq!(only, ["md", "png"]);
        let picks = |name: &str, only: &[&str]| {
            let path = NSString::from_str(&dir.join(name).to_string_lossy());
            can_pick(&NSURL::fileURLWithPath(&path), only)
        };
        assert!(picks("a.md", &only) && picks("B.PNG", &only));
        assert!(!picks("c.zip", &only) && !picks("d", &only));
        assert!(picks("Notes 2.0", &only), "a folder with a dot opens");
        assert!(!picks("Some.app", &only), "an app is no folder of notes");
        assert!(picks("c.zip", &[]), "with no list every file can be picked");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
