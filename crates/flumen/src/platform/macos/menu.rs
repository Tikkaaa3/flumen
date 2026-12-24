//! The menu bar. GPUI makes the menus and dims what can't run where the keys
//! are. What the system does itself, such as Hide or Minimize, goes in after
//! that as the system's own items, which it dims and runs on its own.

use std::cell::Cell;

use gpui::{App, Keystroke, Menu, MenuItem, OsAction, actions};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSInteger, NSString};

use crate::editor as e;
use crate::i18n::{self, Lang, LanguageChanged, tr, trc, tx};
use crate::key_sheet::{ActionFn, boxed, go_focus, go_tasks};
use crate::palette::{NewNotePage, NewNoteSpace, OpenAFile, OpenAFolder, TogglePalette};
use crate::quit_ask::QuitWay;
use crate::search::ToggleSearch;
use crate::shell::{NewScratch, ShowNotes, ToggleSettings};
use crate::tabs::{CloseTab, NewTab, NextTab, OtherPane, PrevTab, ReopenTab, SplitPane};

actions!(app, [Quit]);

/// Whether the app's menus are in a bar of the system's, which stays with no
/// window open.
pub const MENU_BAR: bool = true;

/// One item of a menu.
enum Item {
    /// An action of the app, on its keys in the keymap.
    App(String, ActionFn),
    /// The same, on keys said here.
    On(String, ActionFn, &'static str),
    /// Cut, Copy, Paste and Select All, which also reach the text fields of
    /// the system's own dialogs.
    Text(String, ActionFn, OsAction),
    /// What the system does itself, and its keys, if any.
    System(String, Sel, &'static str),
    /// The services other apps offer.
    Services(String),
    Line,
}

/// What the system must know a menu as.
#[derive(Clone, Copy, PartialEq)]
enum Known {
    Plain,
    /// It lists the open windows there.
    Windows,
    /// It adds its search of the menus there.
    Help,
}

struct Bar {
    title: String,
    known: Known,
    items: Vec<Item>,
}

/// Shows the menu bar, and keeps it in the language and on the keyboard in
/// use. Again once the keys are bound, so the menus show them.
pub fn show_menu_bar(cx: &mut App) {
    if !cx.has_global::<Shown>() {
        cx.set_global(Shown);
        super::keys::hear_context_menu_key();
        dim_behind_dialogs();
        cx.on_action(|_: &Quit, cx| cx.defer(quit));
        cx.observe_global::<LanguageChanged>(build).detach();
        super::keyboard::follow(cx, build);
    }
    build(cx);
}

/// The menu bar has its handlers.
struct Shown;

impl gpui::Global for Shown {}

/// While saves fail, quitting would lose the unsaved changes: the main
/// window comes up with the question instead, and an open dialog, which
/// would cover it, closes.
fn quit(cx: &mut App) {
    if crate::quit_ask::asks(QuitWay::Quit, cx) {
        super::dialogs::cancel_open();
        crate::shell::reopen(cx);
    } else {
        cx.quit();
    }
}

type Validate = extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> Bool;

thread_local! {
    /// GPUI's answer to whether an item can run now.
    static VALIDATE: Cell<Option<Validate>> = const { Cell::new(None) };
}

/// Dims the app's items while a dialog of the system's is open. They would
/// change the note behind it. Once, as the app starts.
fn dim_behind_dialogs() {
    let delegate =
        MainThreadMarker::new().and_then(|main| NSApplication::sharedApplication(main).delegate());
    let Some(delegate) = delegate else {
        return;
    };
    // SAFETY: a delegate is an object.
    let class = unsafe { &*Retained::as_ptr(&delegate).cast::<AnyObject>() }.class();
    let Some(method) = class.instance_method(sel!(validateMenuItem:)) else {
        return;
    };
    // SAFETY: both functions have the signature of `validateMenuItem:`,
    // which takes the item. The class is GPUI's own, made for this one
    // delegate, and only the main thread asks it anything.
    unsafe {
        let gpui = method.set_implementation(std::mem::transmute::<Validate, Imp>(validate));
        VALIDATE.set(Some(std::mem::transmute::<Imp, Validate>(gpui)));
    }
}

extern "C-unwind" fn validate(delegate: &AnyObject, selector: Sel, item: *mut AnyObject) -> Bool {
    // SAFETY: AppKit asks about one of its items, or about none.
    let quits = unsafe { item.cast::<NSMenuItem>().as_ref() }
        .is_some_and(|item| item.keyEquivalent().to_string() == "q");
    match VALIDATE.get() {
        Some(gpui) if quits || !super::dialogs::is_open() => gpui(delegate, selector, item),
        _ => Bool::NO,
    }
}

fn build(cx: &mut App) {
    let bars = bars();
    cx.set_menus(bars.iter().map(Bar::menu).collect::<Vec<_>>());
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    let Some(bar) = app.mainMenu() else {
        return;
    };
    for (n, described) in bars.iter().enumerate() {
        let Some(menu) = bar
            .itemAtIndex(n as NSInteger)
            .and_then(|item| item.submenu())
        else {
            continue;
        };
        described.finish(&menu, &app, main);
    }
}

impl Bar {
    /// The menu as GPUI makes it. A line holds the place of each item that
    /// is the system's.
    fn menu(&self) -> Menu {
        let items = self.items.iter().map(|item| match item {
            Item::App(name, action) | Item::On(name, action, _) => MenuItem::Action {
                name: name.clone().into(),
                action: action(),
                os_action: None,
                checked: false,
                disabled: false,
            },
            Item::Text(name, action, os) => MenuItem::Action {
                name: name.clone().into(),
                action: action(),
                os_action: Some(*os),
                checked: false,
                disabled: false,
            },
            Item::System(..) | Item::Services(_) | Item::Line => MenuItem::separator(),
        });
        Menu::new(self.title.clone()).items(items)
    }

    /// Puts in what GPUI can't.
    fn finish(&self, menu: &NSMenu, app: &NSApplication, main: MainThreadMarker) {
        for (n, item) in self.items.iter().enumerate() {
            let at = n as NSInteger;
            match item {
                Item::App(..) | Item::Text(..) => {}
                Item::On(_, _, keys) => {
                    if let Some(item) = menu.itemAtIndex(at) {
                        set_keys(&item, keys);
                    }
                }
                Item::System(name, selector, keys) => {
                    let item = NSMenuItem::new(main);
                    item.setTitle(&NSString::from_str(name));
                    // SAFETY: a method of the application or of its window,
                    // which each takes the sender it is given.
                    unsafe { item.setAction(Some(*selector)) };
                    set_keys(&item, keys);
                    put(menu, &item, at);
                }
                Item::Services(name) => {
                    let services = NSMenu::new(main);
                    let item = NSMenuItem::new(main);
                    item.setTitle(&NSString::from_str(name));
                    item.setSubmenu(Some(&services));
                    app.setServicesMenu(Some(&services));
                    put(menu, &item, at);
                }
                Item::Line => {}
            }
        }
        match self.known {
            Known::Plain => {}
            Known::Windows => app.setWindowsMenu(Some(menu)),
            Known::Help => app.setHelpMenu(Some(menu)),
        }
    }
}

/// Puts `item` in the place a line held for it.
fn put(menu: &NSMenu, item: &NSMenuItem, at: NSInteger) {
    if at < menu.numberOfItems() {
        menu.removeItemAtIndex(at);
        menu.insertItem_atIndex(item, at);
    }
}

/// Has the item show and take `keys`, written as the keymap writes them for
/// a US keyboard.
fn set_keys(item: &NSMenuItem, keys: &'static str) {
    let here = super::keyboard::keys_here(keys);
    let Some(Ok(keys)) = here.first().map(|keys| Keystroke::parse(keys)) else {
        return;
    };
    let held = keys.modifiers;
    let mut mask = NSEventModifierFlags::empty();
    for (on, flag) in [
        (held.platform, NSEventModifierFlags::Command),
        (held.control, NSEventModifierFlags::Control),
        (held.alt, NSEventModifierFlags::Option),
        (held.shift, NSEventModifierFlags::Shift),
    ] {
        mask.set(flag, on);
    }
    let key = match keys.key.as_str() {
        "tab" => "\t",
        key => key,
    };
    item.setKeyEquivalent(&NSString::from_str(key));
    item.setKeyEquivalentModifierMask(mask);
}

/// A name of the app's as a Mac's menus write it: in English every word but
/// a small one between two others starts with a capital.
fn title(name: &str) -> String {
    if i18n::current() != Lang::En {
        return name.to_owned();
    }
    let last = name.split(' ').count() - 1;
    name.split(' ')
        .enumerate()
        .map(|(n, word)| {
            let small =
                n > 0 && n < last && matches!(word, "a" | "and" | "in" | "the" | "to" | "of");
            let mut letters = word.chars();
            match letters.next() {
                Some(first) if !small => first.to_uppercase().chain(letters).collect(),
                _ => word.to_owned(),
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

fn bars() -> Vec<Bar> {
    use Item::{App, Line, On, Services, System, Text};
    let app = |name: &str, action: ActionFn| App(title(tr(name)), action);
    let on = |name: &str, action: ActionFn, keys| On(title(tr(name)), action, keys);
    let text = |name: &str, action: ActionFn, os| Text(title(tr(name)), action, os);
    let bar = |title: &str, known, items| Bar {
        title: title.to_owned(),
        known,
        items,
    };
    vec![
        bar(
            "Flumen",
            Known::Plain,
            vec![
                System(
                    tr("About Flumen").into(),
                    sel!(orderFrontStandardAboutPanel:),
                    "",
                ),
                Line,
                App(tr("Settings\u{2026}").into(), boxed::<ToggleSettings>),
                Line,
                Services(tr("Services").into()),
                Line,
                System(tr("Hide Flumen").into(), sel!(hide:), "cmd-h"),
                System(
                    tr("Hide Others").into(),
                    sel!(hideOtherApplications:),
                    "cmd-alt-h",
                ),
                System(tr("Show All").into(), sel!(unhideAllApplications:), ""),
                Line,
                On(tr("Quit Flumen").into(), boxed::<Quit>, "cmd-q"),
            ],
        ),
        bar(
            trc("menu bar", "File"),
            Known::Plain,
            vec![
                app(tx("New scratch note"), boxed::<NewScratch>),
                app(tx("New note page"), boxed::<NewNotePage>),
                app(tx("New note space"), boxed::<NewNoteSpace>),
                Line,
                app(tx("Open a file\u{2026}"), boxed::<OpenAFile>),
                app(tx("Open a folder\u{2026}"), boxed::<OpenAFolder>),
                Line,
                app(tx("New tab"), boxed::<NewTab>),
                app(tx("Reopen closed tab"), boxed::<ReopenTab>),
                Line,
                app(tx("Close tab"), boxed::<CloseTab>),
                System(
                    tr("Close Window").into(),
                    sel!(performClose:),
                    "cmd-shift-w",
                ),
            ],
        ),
        bar(
            trc("menu bar", "Edit"),
            Known::Plain,
            vec![
                app(tx("Undo"), boxed::<e::Undo>),
                app(tx("Redo"), boxed::<e::Redo>),
                Line,
                text(tx("Cut"), boxed::<e::Cut>, OsAction::Cut),
                text(tx("Copy"), boxed::<e::Copy>, OsAction::Copy),
                text(tx("Paste"), boxed::<e::Paste>, OsAction::Paste),
                text(tx("Select all"), boxed::<e::SelectAll>, OsAction::SelectAll),
                Line,
                app(tx("Find in note"), boxed::<e::FindInNote>),
                app(tx("Find next"), boxed::<e::FindNext>),
                app(tx("Find previous"), boxed::<e::FindPrev>),
            ],
        ),
        bar(
            trc("menu bar", "Format"),
            Known::Plain,
            vec![
                app(tx("Bold"), boxed::<e::Bold>),
                app(tx("Italic"), boxed::<e::Italic>),
                app(tx("Strikethrough"), boxed::<e::StrikeText>),
                app(tx("Highlight"), boxed::<e::HighlightText>),
                app(tx("Inline code"), boxed::<e::InlineCode>),
                Line,
                app(tx("Link\u{2026}"), boxed::<e::EditLink>),
            ],
        ),
        bar(
            trc("menu bar", "View"),
            Known::Plain,
            vec![
                app(tx("Notes bar"), boxed::<ShowNotes>),
                app(tx("Focus"), go_focus),
                app(tx("Tasks"), go_tasks),
                Line,
                app(tx("Search notes and tasks"), boxed::<ToggleSearch>),
                app(tx("Commands"), boxed::<TogglePalette>),
                Line,
                app(tx("Split"), boxed::<SplitPane>),
                app(tx("Other pane"), boxed::<OtherPane>),
                Line,
                app(tx("Actual size"), boxed::<e::ZoomReset>),
                on(tx("Zoom in"), boxed::<e::ZoomIn>, "cmd-+"),
                app(tx("Zoom out"), boxed::<e::ZoomOut>),
                Line,
                System(
                    tr("Enter Full Screen").into(),
                    sel!(toggleFullScreen:),
                    "ctrl-cmd-f",
                ),
            ],
        ),
        bar(
            trc("menu bar", "Window"),
            Known::Windows,
            vec![
                System(tr("Minimize").into(), sel!(performMiniaturize:), "cmd-m"),
                System(trc("window menu", "Zoom").into(), sel!(performZoom:), ""),
                Line,
                on(tx("Next tab"), boxed::<NextTab>, "ctrl-tab"),
                on(tx("Previous tab"), boxed::<PrevTab>, "ctrl-shift-tab"),
                Line,
                System(tr("Bring All to Front").into(), sel!(arrangeInFront:), ""),
            ],
        ),
        bar(
            trc("menu bar", "Help"),
            Known::Help,
            vec![app(
                tx("Keyboard shortcuts"),
                boxed::<crate::key_sheet::ToggleKeys>,
            )],
        ),
    ]
}
