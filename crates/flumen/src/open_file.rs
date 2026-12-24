//! **Open**: one way in for every file Flumen shows. A PDF opens as a PDF
//! note. An image makes a new note space holding it, a Markdown or text
//! file a new note page from it, a `.canvas` file a note space, and a
//! `.tsv` or `.csv` file a note page of its flashcards, each named after
//! the file. A
//! folder brings in every file of those kinds in it (`open_folder.rs`). The
//! new tab page's **Open**, the notes bar's `+`, a drop on the window, and
//! **Open with** in Explorer or Finder all come here.

use crate::i18n::{tr, trc, tx};
use std::path::{Path, PathBuf};

use std::time::{Duration, Instant};

use flumen_model::{
    CanvasNodeSpec, CanvasSpec, DEFAULT_AI_TAG, Document, FrontMatter, ImportNote, SpaceId,
    VaultBuild, hash_tags, parse_canvas_markdown, parse_cards_csv, parse_cards_tsv,
    parse_markdown_report, read_front_matter,
};
use gpui::{
    App, Entity, Global, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, WindowTextSystem, div, prelude::FluentBuilder, px,
};

use crate::clock::Clock;
use crate::editor::{canvas_image_width, measure_box};
use crate::images::Images;
use crate::keys;
use crate::pdf::{Notice, PdfAnswer};
use crate::platform::{self, FileKind};
use crate::replay::{probe, probing};
use crate::shell::AppLibrary;
use crate::theme::Theme;

/// The dialog's list of kinds: everything Flumen opens first, then each
/// kind alone.
const KINDS: &[FileKind] = &[
    (
        tx("Files Flumen opens"),
        "*.pdf;*.png;*.jpg;*.jpeg;*.jfif;*.gif;*.webp;*.bmp;*.md;*.markdown;*.txt;*.canvas;*.tsv;*.csv",
    ),
    (tx("PDFs"), "*.pdf"),
    (tx("Images"), "*.png;*.jpg;*.jpeg;*.jfif;*.gif;*.webp;*.bmp"),
    (tx("Markdown and text"), "*.md;*.markdown;*.txt"),
    (tx("JSON Canvas"), "*.canvas"),
    (tx("Flashcards (TSV or CSV)"), "*.tsv;*.csv"),
];

pub const IMAGES: [&str; 7] = ["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp"];
const TEXTS: [&str; 3] = ["md", "markdown", "txt"];

/// The largest Markdown or text file Flumen opens, so a huge log can't
/// freeze the window it lands in.
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
/// How many of the import's notes the notice names before "and n more".
const NOTES_SHOWN: usize = 4;
/// The largest flashcard file Flumen reads.
const MAX_TSV_BYTES: u64 = 16 * 1024 * 1024;

/// How long the window's thread spends bringing in a folder's notes
/// before it lets a frame paint.
const STEP_BUDGET: Duration = Duration::from_millis(8);
/// How many notes one step of a folder's import holds before it looks at
/// the clock.
const STEP_NOTES: usize = 8;

/// Set while a folder is being read, so a second waits for the first.
#[derive(Default)]
struct FolderBusy(bool);

impl Global for FolderBusy {}

/// A dropped folder, waiting for its question to be answered.
struct FolderAsk {
    path: PathBuf,
    name: String,
    files: usize,
    library: Entity<AppLibrary>,
}

#[derive(Default)]
struct FolderAsking(Option<FolderAsk>);

impl Global for FolderAsking {}

/// What Flumen makes of a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Pdf,
    Image,
    Text,
    Canvas,
    Cards,
}

/// The kind of `path` by its extension, or `None` for a file Flumen
/// doesn't open.
pub fn kind_of(path: &Path) -> Option<Kind> {
    if crate::pdf::is_pdf(path) {
        return Some(Kind::Pdf);
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if IMAGES.contains(&ext.as_str()) {
        Some(Kind::Image)
    } else if TEXTS.contains(&ext.as_str()) {
        Some(Kind::Text)
    } else if ext == "canvas" {
        Some(Kind::Canvas)
    } else if ext == "tsv" || ext == "csv" {
        Some(Kind::Cards)
    } else {
        None
    }
}

/// **Open a folder...**: the folder dialog, then everything Flumen opens in
/// the folder picked comes in. A replay answers with a `pdf` answer step
/// naming the folder.
pub fn pick_folder_and_open(library: Entity<AppLibrary>, window: &mut Window, cx: &mut App) {
    if let Some(answer) = cx.global_mut::<PdfAnswer>().0.take() {
        match answer {
            Ok(path) => open_picked(vec![path], library, cx),
            Err(error) => say(trf!("The folder wasn’t opened: {error}", error = error), cx),
        }
        return;
    }
    if probing(cx) {
        eprintln!("replay: the folder dialog opens only after a pdf answer step");
        return;
    }
    let owner = platform::Hwnd::try_of(window);
    let answer = platform::pick_folder(owner);
    cx.spawn(async move |cx| match answer.recv().await {
        Ok(Ok(Some(path))) => cx.update(|cx| open_picked(vec![path], library, cx)),
        Ok(Ok(None)) | Err(_) => {}
        Ok(Err(error)) => {
            cx.update(|cx| say(trf!("The folder dialog failed: {error}", error = error), cx))
        }
    })
    .detach();
}

/// **Browse files...** and **Open a file...**: the open dialog, listing
/// only what Flumen opens, then each file picked opens in its own tab. A
/// replay never opens the dialog; it answers with a `pdf` answer step.
pub fn pick_and_open(library: Entity<AppLibrary>, window: &mut Window, cx: &mut App) {
    if let Some(answer) = cx.global_mut::<PdfAnswer>().0.take() {
        match answer {
            Ok(path) => open_picked(vec![path], library, cx),
            Err(error) => say(trf!("The file wasn’t opened: {error}", error = error), cx),
        }
        return;
    }
    if probing(cx) {
        eprintln!("replay: the open dialog opens only after a pdf answer step");
        return;
    }
    let owner = platform::Hwnd::try_of(window);
    let answer = platform::pick_files(owner, KINDS);
    cx.spawn(async move |cx| match answer.recv().await {
        Ok(Ok(paths)) => cx.update(|cx| open_picked(paths, library, cx)),
        Ok(Err(error)) => {
            cx.update(|cx| say(trf!("The open dialog failed: {error}", error = error), cx))
        }
        Err(_) => {}
    })
    .detach();
}

/// Opens each of `paths`, dropped on the window or named at launch, as its
/// kind says. A folder asks first, since a stray drop could bring in
/// thousands of notes. A file Flumen doesn't open gets a notice and opens
/// nothing.
pub fn open_paths(paths: Vec<PathBuf>, library: Entity<AppLibrary>, cx: &mut App) {
    open_each(paths, library, true, cx);
}

/// Opens the files a Mac gives Flumen for as long as it runs, those it was
/// started with first, and brings the window forward for them.
#[cfg(target_os = "macos")]
pub fn open_given(
    files: async_channel::Receiver<Vec<PathBuf>>,
    library: Entity<AppLibrary>,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        while let Ok(paths) = files.recv().await {
            cx.update(|cx| {
                open_paths(paths, library.clone(), cx);
                crate::shell::reopen(cx);
            });
        }
    })
    .detach();
}

/// Opens each of `paths` picked in a dialog, as `open_paths` does, but a
/// folder opens at once: picking it was the question.
fn open_picked(paths: Vec<PathBuf>, library: Entity<AppLibrary>, cx: &mut App) {
    open_each(paths, library, false, cx);
}

fn open_each(paths: Vec<PathBuf>, library: Entity<AppLibrary>, ask: bool, cx: &mut App) {
    let mut refused = vec![];
    for path in paths {
        if std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            match ask {
                true => ask_folder(path, library.clone(), cx),
                false => open_folder(path, library.clone(), cx),
            }
            continue;
        }
        match kind_of(&path) {
            Some(Kind::Pdf) => crate::pdf::open_path(path, false, library.clone(), cx),
            Some(Kind::Image) => open_image(path, library.clone(), cx),
            Some(Kind::Text) => open_text(path, library.clone(), cx),
            Some(Kind::Canvas) => open_canvas(path, library.clone(), cx),
            Some(Kind::Cards) => open_cards(path, None, library.clone(), cx),
            None => refused.push(file_name(&path)),
        }
    }
    if !refused.is_empty() {
        say(
            trf!(
                "Flumen opens PDFs, images, Markdown and text files, JSON Canvas files, flashcards (TSV or CSV), and folders, so it didn’t open {files}.",
                files = refused.join(", ")
            ),
            cx,
        );
    }
}

/// Reads a `.tsv` or `.csv` flashcard file and adds its cards to `into`,
/// or to a new note page named after the file, which opens. A `.csv`
/// file's first column is the question and its second the answer.
pub fn open_cards(path: PathBuf, into: Option<SpaceId>, library: Entity<AppLibrary>, cx: &mut App) {
    let name = file_name(&path);
    let csv = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"));
    let read = cx.background_executor().spawn(async move {
        let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_TSV_BYTES {
            return Err(tr("it is larger than 16 MB").to_owned());
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes);
        match csv {
            true => parse_cards_csv(&text).map_err(|_| {
                tr("no row holds a question in its first column and an answer in its second")
                    .to_owned()
            }),
            false => Ok(parse_cards_tsv(&text)),
        }
    });
    cx.spawn(async move |cx| {
        let cards = read.await;
        cx.update(|cx| {
            let cards = match cards {
                Ok(cards) if cards.is_empty() => {
                    return say(trf!("{name} holds no flashcards.", name = name), cx);
                }
                Ok(cards) => cards,
                Err(error) => {
                    return say(
                        trf!(
                            "{name} can’t be opened: {error}.",
                            name = name,
                            error = error
                        ),
                        cx,
                    );
                }
            };
            let now = Clock::now(cx);
            let added = library.update(cx, |library, cx| {
                let added = match into {
                    None => library
                        .import_cards_as_new_note(Some(&stem(&name)), cards, now)
                        .map(|(_, count)| count)
                        .ok_or(()),
                    Some(space) => library.import_cards(space, cards, now).map_err(|_| ()),
                };
                cx.notify();
                added
            });
            let line = match added {
                Ok(count) => trn!(
                    "Added {count} card from {name}.",
                    "Added {count} cards from {name}.",
                    count,
                    name = name
                ),
                Err(()) => trf!(
                    "The cards in {name} couldn’t be added to this note.",
                    name = name
                ),
            };
            if probing(cx) {
                println!("open-cards file={name:?} {line:?}");
            }
            say(line, cx);
        });
    })
    .detach();
}

/// Reads a `.canvas` file into a new note space, as the folder import
/// reads one.
fn open_canvas(path: PathBuf, library: Entity<AppLibrary>, cx: &mut App) {
    let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
        return;
    };
    let name = file_name(&path);
    let read = cx
        .background_executor()
        .spawn(async move { crate::open_folder::read_canvas_file(&path, &store) });
    cx.spawn(async move |cx| {
        let read = read.await;
        cx.update(|cx| {
            let (spec, frames, left_out) = match read {
                Ok(read) => read,
                Err(error) => {
                    return say(
                        trf!(
                            "{name} can’t be opened: {error}.",
                            name = name,
                            error = error
                        ),
                        cx,
                    );
                }
            };
            let now = Clock::now(cx);
            let wts = WindowTextSystem::new(cx.text_system().clone());
            let measure = |doc: &Document, id| measure_box(doc, id, &wts);
            let made = library.update(cx, |library, cx| {
                let made =
                    library.import_canvas_file(Some(&stem(&name)), spec, &frames, &measure, now);
                cx.notify();
                made
            });
            if made.is_err() {
                return say(
                    trf!("{name} can’t be opened as a note space.", name = name),
                    cx,
                );
            }
            if !left_out.is_empty() {
                say(
                    trf!(
                        "Opened {name}. {left_out}",
                        name = name,
                        left_out = left_line(&left_out)
                    ),
                    cx,
                );
            }
        });
    })
    .detach();
}

/// The tags an opened file never gives a note: the AI apps bridge's
/// allowlist tag, `ai` and the one it is set to, so a file can't share a
/// note with AI apps without the person tagging it.
fn withheld_tags(library: &Entity<AppLibrary>, cx: &App) -> Vec<String> {
    let mut tags = vec![DEFAULT_AI_TAG.to_owned()];
    let tag = crate::mcp::get(cx).map_or_else(
        || library.read(cx).ai_tag().as_str().to_owned(),
        |bridge| bridge.read(cx).settings().allowlist_tag.clone(),
    );
    if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
        tags.push(tag);
    }
    tags
}

/// The notice's words for a withheld tag a file named.
fn left_off_line(tag: &str) -> String {
    trf!(
        "The tag {tag} was left off; tag notes yourself to share them with AI apps.",
        tag = tag
    )
}

/// Counts what dropped folder `path` holds on a background thread, then
/// asks in the notice line whether to open it.
fn ask_folder(path: PathBuf, library: Entity<AppLibrary>, cx: &mut App) {
    let name = file_name(&path);
    let counting = path.clone();
    let count = cx
        .background_executor()
        .spawn(async move { crate::open_folder::count_files(&counting) });
    cx.spawn(async move |cx| {
        let files = count.await;
        cx.update(|cx| {
            if files == 0 {
                return say(trf!("{name} holds nothing Flumen opens.", name = name), cx);
            }
            if probing(cx) {
                println!("open-folder-ask name={name:?} files={files}");
            }
            cx.default_global::<FolderAsking>().0 = Some(FolderAsk {
                path,
                name,
                files,
                library,
            });
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Answers a dropped folder's question: opens it, or forgets it.
fn answer_folder(open: bool, cx: &mut App) {
    let Some(ask) = cx.default_global::<FolderAsking>().0.take() else {
        return;
    };
    cx.refresh_windows();
    if open {
        open_folder(ask.path, ask.library, cx);
    }
}

/// The question a dropped folder asks, in the notice line's place: "Open
/// the folder Vault? 120 files", with **Cancel** and **Open**.
pub fn folder_ask_bar(theme: &Theme, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let ask = cx.try_global::<FolderAsking>()?.0.as_ref()?;
    let text = trn!(
        "Open the folder {name}? {count} file",
        "Open the folder {name}? {count} files",
        ask.files,
        name = ask.name,
        count = thousands(ask.files)
    );
    let button = |id: &'static str, label: &'static str, open: bool, theme: &Theme| {
        let hover = theme.hover;
        let accent = theme.accent;
        keys::tab_stop(div().id(id), Role::Button, label, theme)
            .relative()
            .px(px(10.))
            .py(px(2.))
            .rounded(px(4.))
            .border_1()
            .border_color(if open { theme.accent } else { theme.border })
            .when(open, move |b| b.text_color(accent))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .on_click(move |_, _, cx| answer_folder(open, cx))
            .child(label)
            .child(probe(id, 0))
    };
    Some(
        // It takes the keys as it asks, so a screen reader reads it out.
        keys::hold(div(), "folder-ask", true, cx)
            .id("folder-ask")
            .role(Role::AlertDialog)
            .on_key_down(|event, _, cx| {
                if keys::is_escape(event) {
                    cx.stop_propagation();
                    answer_folder(false, cx);
                }
            })
            .aria_label(text.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(6.))
            .bg(theme.chrome)
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(13.))
            .child(div().flex_1().child(text))
            .child(probe("folder-ask", 0))
            .child(button("folder-ask-cancel", tr("Cancel"), false, theme))
            .child(button("folder-ask-open", tr("Open"), true, theme)),
    )
}

/// `n` with a comma between each three digits, as `2,000`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, c) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Brings in folder `path` and everything Flumen opens in it, and says in
/// one notice how many notes came in and what was left out. The files are
/// read, parsed, and built into notes on a background thread; the window's
/// thread then holds them a few at a time, `STEP_BUDGET` at most before
/// each frame, measuring a note space's boxes as they go in.
fn open_folder(path: PathBuf, library: Entity<AppLibrary>, cx: &mut App) {
    let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
        return;
    };
    let name = file_name(&path);
    let busy = cx.default_global::<FolderBusy>();
    if busy.0 {
        return say(
            tr("Flumen is still opening a folder; open this one when it’s done.").into(),
            cx,
        );
    }
    busy.0 = true;
    say(trf!("Opening {name}\u{2026}", name = name), cx);
    if probing(cx) {
        watch_gaps(cx);
    }
    let now = Clock::now(cx);
    let titles = library.read(cx).note_titles();
    let read = cx.background_executor().spawn(async move {
        let mut plan = crate::open_folder::read_folder(&path, &store);
        let files = std::mem::take(&mut plan.files);
        let build = VaultBuild::new(&plan.root, files, titles, now);
        (plan, build)
    });
    cx.spawn(async move |cx| {
        let (plan, mut build) = read.await;
        let total = build.left();
        let mut worst = Duration::ZERO;
        let mut spent = Duration::ZERO;
        let mut steps = 0usize;
        loop {
            let done = cx.update(|cx| {
                let started = Instant::now();
                let withheld = withheld_tags(&library, cx);
                let withheld: Vec<&str> = withheld.iter().map(String::as_str).collect();
                let wts = WindowTextSystem::new(cx.text_system().clone());
                let measure = |doc: &Document, id| measure_box(doc, id, &wts);
                let done = library.update(cx, |library, cx| {
                    let mut done = false;
                    while !done && started.elapsed() < STEP_BUDGET {
                        done = library.import_vault_step(
                            &mut build,
                            &measure,
                            &withheld,
                            now,
                            STEP_NOTES,
                        );
                    }
                    cx.notify();
                    done
                });
                if !done {
                    let n = total - build.left();
                    say(
                        trn!(
                            "Opening {name}\u{2026} {done} of {count} note",
                            "Opening {name}\u{2026} {done} of {count} notes",
                            total,
                            name = name,
                            done = thousands(n),
                            count = thousands(total)
                        ),
                        cx,
                    );
                }
                let took = started.elapsed();
                worst = worst.max(took);
                spent += took;
                steps += 1;
                done
            });
            if done {
                break;
            }
            // Lets a frame paint before the next step.
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
        }
        cx.update(|cx| {
            cx.global_mut::<FolderBusy>().0 = false;
            let made = build.into_made();
            let folder = made
                .folder
                .map(|id| library.read(cx).folder_path(id))
                .unwrap_or_default();
            let mut left_out = plan.left_out;
            left_out.extend(
                made.emptied
                    .iter()
                    .map(|title| trf!("the drawing of {title} (it came in empty)", title = title)),
            );
            if made.stopped > 0 {
                left_out.push(trn!(
                    "{count} note (its folder was deleted while it came in)",
                    "{count} notes (their folder was deleted while they came in)",
                    made.stopped
                ));
            }
            if probing(cx) {
                println!(
                    "open-folder name={name:?} notes={} folder={folder:?} changed={} steps={steps} ui-ms={} worst-step-ms={} left-off={:?} left-out={:?}",
                    made.notes.len(),
                    plan.changed,
                    spent.as_millis(),
                    worst.as_millis(),
                    made.left_off,
                    left_out
                );
            }
            let mut line = match made.notes.len() {
                0 => trf!("{name} holds nothing Flumen opens.", name = name),
                n => trn!(
                    "Opened {name}: {count} note, in the folder {folder}.",
                    "Opened {name}: {count} notes, in the folder {folder}.",
                    n,
                    name = name,
                    folder = folder,
                    count = thousands(n)
                ),
            };
            if plan.changed > 0 {
                line.push(' ');
                line.push_str(&trn!(
                    "Flumen changed what it has no place for in {count} file.",
                    "Flumen changed what it has no place for in {count} files.",
                    plan.changed
                ));
            }
            if let Some(tag) = &made.left_off {
                line.push(' ');
                line.push_str(&left_off_line(tag));
            }
            if !left_out.is_empty() {
                line.push(' ');
                line.push_str(&left_line(&left_out));
            }
            say(line, cx);
        });
    })
    .detach();
}

/// A replay's measure of how long the window stood still: the longest gap
/// between ticks of a 5 ms timer on the window's thread, over 20 seconds.
fn watch_gaps(cx: &mut App) {
    cx.spawn(async move |cx| {
        let start = std::time::Instant::now();
        let mut last = start;
        let mut worst = std::time::Duration::ZERO;
        while start.elapsed() < std::time::Duration::from_secs(20) {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(5))
                .await;
            let now = std::time::Instant::now();
            worst = worst.max(now - last);
            last = now;
        }
        println!("open-folder-gap max-ms={}", worst.as_millis());
    })
    .detach();
}

/// What an import left out, in one sentence that names the first few.
fn left_line(left_out: &[String]) -> String {
    let mut parts: Vec<String> = left_out.iter().take(NOTES_SHOWN).cloned().collect();
    if left_out.len() > NOTES_SHOWN {
        parts.push(trn!(
            "and {count} more",
            "and {count} more",
            left_out.len() - NOTES_SHOWN
        ));
    }
    trf!(
        "Left out: {list}.",
        list = parts.join(trc("list separator", "; "))
    )
}

/// Stores the image and makes a note space holding it at its own size, up
/// to a box's widest, named after the file.
fn open_image(path: PathBuf, library: Entity<AppLibrary>, cx: &mut App) {
    let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
        return;
    };
    let name = file_name(&path);
    let stored = cx.background_executor().spawn(async move {
        let bytes = flumen_store::read_image_file(&path).map_err(put_error)?;
        store.put(&bytes).map_err(put_error)
    });
    cx.spawn(async move |cx| {
        let stored = stored.await;
        cx.update(|cx| {
            let image = match stored {
                Ok(image) => image,
                Err(error) => {
                    return say(
                        trf!(
                            "{name} can’t be opened: {error}.",
                            name = name,
                            error = error
                        ),
                        cx,
                    );
                }
            };
            let spec = CanvasSpec {
                nodes: vec![CanvasNodeSpec {
                    fill: None,
                    key: None,
                    x: 0.,
                    y: 0.,
                    width: canvas_image_width(image),
                    height: None,
                    border: None,
                    markdown: String::new(),
                    layer: None,
                    image: Some(image),
                    alt: String::new(),
                    card: None,
                }],
                shapes: vec![],
                edges: vec![],
            };
            let now = Clock::now(cx);
            let wts = WindowTextSystem::new(cx.text_system().clone());
            let measure = |doc: &Document, id| measure_box(doc, id, &wts);
            let made = library.update(cx, |library, cx| {
                let made = library.import_canvas(Some(&stem(&name)), spec, &measure, now);
                cx.notify();
                made
            });
            if made.is_err() {
                say(
                    trf!("{name} can’t be opened as a note space.", name = name),
                    cx,
                );
            }
        });
    })
    .detach();
}

/// Reads a Markdown or text file into a new note page through the
/// importer the AI apps' tools use, and says what it couldn't keep. A
/// `.txt` file keeps each of its lines a line of its own.
fn open_text(path: PathBuf, library: Entity<AppLibrary>, cx: &mut App) {
    let name = file_name(&path);
    let plain = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
    let read = cx.background_executor().spawn(async move {
        let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_TEXT_BYTES {
            return Err(tr("it is larger than 4 MB, the most Flumen opens as a note").to_owned());
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text
            .strip_prefix('\u{feff}')
            .unwrap_or(&text)
            .replace("\r\n", "\n");
        // A Markdown file's front matter gives the note its tags, its other
        // names (`aliases`, and a `title:` other than the file's name), and
        // its details; a nested value is left out with a note. `#tags` in
        // its text tag the note too.
        let (body, front) = match plain {
            true => (text.as_str(), FrontMatter::default()),
            false => read_front_matter(&text),
        };
        let (blocks, mut notes) = match plain {
            true => (parse_canvas_markdown(body), vec![]),
            false => parse_markdown_report(body),
        };
        for note in &mut notes {
            note.line += front.lines;
        }
        notes.splice(0..0, front.notes());
        let mut tags = front.tags.clone();
        for tag in hash_tags(&blocks) {
            if !tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                tags.push(tag);
            }
        }
        // Folded question and answer callouts are left as they are, and the
        // notice offers to make them flashcards.
        let cards = flumen_model::parsed_callout_cards(&blocks);
        Ok((blocks, notes, tags, cards, front))
    });
    cx.spawn(async move |cx| {
        let parsed = read.await;
        cx.update(|cx| {
            let (blocks, notes, tags, cards, front) = match parsed {
                Ok(parsed) => parsed,
                Err(error) => {
                    return say(
                        trf!(
                            "{name} can’t be opened: {error}.",
                            name = name,
                            error = error
                        ),
                        cx,
                    );
                }
            };
            let now = Clock::now(cx);
            let withheld = withheld_tags(&library, cx);
            let withheld: Vec<&str> = withheld.iter().map(String::as_str).collect();
            let (space, left_off) = library.update(cx, |library, cx| {
                let title = stem(&name);
                let made = library.import_page(Some(&title), blocks, &tags, &withheld, now);
                let names = front.names_for(&title);
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let details: Vec<(&str, &str)> = front
                    .details
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect();
                let _ = library.set_space_names(made.0, &names);
                let _ = library.set_space_details(made.0, &details);
                cx.notify();
                made
            });
            if probing(cx) {
                println!("open-text file={name:?} left-off={left_off:?}");
            }
            let notice = match (changed_notice(&name, &notes), left_off) {
                (Some(notice), Some(tag)) => Some(Notice {
                    line: trf!(
                        "{notice} {left_off}",
                        notice = notice.line,
                        left_off = left_off_line(&tag)
                    ),
                    ..notice
                }),
                (None, Some(tag)) => Some(Notice::line(trf!(
                    "Opened {name}. {left_off}",
                    name = name,
                    left_off = left_off_line(&tag)
                ))),
                (notice, None) => notice,
            };
            let notice = card_offer(notice, &name, cards, library.clone(), space);
            if let Some(notice) = notice {
                crate::pdf::say(notice.for_note(space), cx);
            }
        });
    })
    .detach();
}

/// The notice with the offer to make `cards` flashcards of the callouts
/// that read as them, as one undo step, when there are any.
fn card_offer(
    notice: Option<Notice>,
    name: &str,
    cards: usize,
    library: Entity<AppLibrary>,
    space: SpaceId,
) -> Option<Notice> {
    if cards == 0 {
        return notice;
    }
    let notice = notice.unwrap_or_else(|| Notice::line(trf!("Opened {name}.", name = name)));
    let run = move |cx: &mut App| {
        let now = Clock::now(cx);
        library.update(cx, |library, cx| {
            library.edit(
                space,
                flumen_model::Selected::Nothing,
                flumen_model::Edit::CardsFromCallouts,
                now,
            );
            cx.notify();
        });
    };
    Some(Notice {
        line: format!("{} {}", notice.line, card_offer_line(cards)),
        action: Some(crate::pdf::NoticeAction {
            label: tr("Make them cards").into(),
            run: std::rc::Rc::new(run),
        }),
        ..notice
    })
}

/// How many callouts read as flashcards, as the notice says it.
fn card_offer_line(cards: usize) -> String {
    trn!(
        "{count} callout reads as a flashcard.",
        "{count} callouts read as flashcards.",
        cards
    )
}

/// The notice for what an import changed, or `None` when it kept all: a
/// short line that counts the changes, and each one for **Show** to list.
fn changed_notice(name: &str, notes: &[ImportNote]) -> Option<Notice> {
    if notes.is_empty() {
        return None;
    }
    let count = trn!(
        "{count} thing changed",
        "{count} things changed",
        notes.len()
    );
    let details = notes
        .iter()
        .map(|note| {
            trf!(
                "Line {line}: {was} became {now}",
                line = note.line,
                was = note.construct,
                now = note.became
            )
        })
        .collect();
    Some(
        Notice::line(trf!("Opened {name}. {count}.", name = name, count = count))
            .with_details(details),
    )
}

/// Why an image wasn't stored, in words.
fn put_error(error: flumen_store::PutError) -> String {
    match error {
        flumen_store::PutError::NotAnImage => {
            tr("it isn’t a PNG, JPEG, GIF, WebP, or BMP image").into()
        }
        flumen_store::PutError::TooLarge => tr("the image is too large").into(),
        flumen_store::PutError::Io(error) => error.to_string(),
    }
}

/// Puts `text` in the window's notice line.
fn say(text: String, cx: &mut App) {
    crate::pdf::say(Notice::line(text), cx);
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.display().to_string(), crate::platform::name_text)
}

/// A file's name without its extension, as a note's name.
fn stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map_or_else(|| name.to_owned(), |s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_is_opened_as_its_kind() {
        assert_eq!(kind_of(Path::new(r"C:\a\Report.PDF")), Some(Kind::Pdf));
        assert_eq!(kind_of(Path::new("shot.JPEG")), Some(Kind::Image));
        assert_eq!(kind_of(Path::new("notes.markdown")), Some(Kind::Text));
        assert_eq!(kind_of(Path::new("todo.txt")), Some(Kind::Text));
        assert_eq!(kind_of(Path::new("deck.tsv")), Some(Kind::Cards));
        assert_eq!(kind_of(Path::new("Flashcards.CSV")), Some(Kind::Cards));
        assert_eq!(kind_of(Path::new("song.mp3")), None);
        assert_eq!(kind_of(Path::new("README")), None);
    }

    #[test]
    fn the_card_offer_counts_the_callouts_that_read_as_cards() {
        assert_eq!(card_offer_line(1), "1 callout reads as a flashcard.");
        assert_eq!(card_offer_line(3), "3 callouts read as flashcards.");
    }

    #[test]
    fn the_notice_counts_what_changed_and_show_lists_each() {
        let note = |line| ImportNote {
            line,
            construct: "nested quote",
            became: "one quote".into(),
        };
        assert!(changed_notice("a.md", &[]).is_none());
        let notice = changed_notice("a.md", &(1..=3).map(note).collect::<Vec<_>>()).unwrap();
        assert_eq!(notice.line, "Opened a.md. 3 things changed.");
        assert_eq!(notice.details.len(), 3);
        assert_eq!(notice.details[0], "Line 1: nested quote became one quote");
        assert!(!notice.open && notice.action.is_none());
        let one = changed_notice("a.md", &[note(4)]).unwrap();
        assert_eq!(one.line, "Opened a.md. 1 thing changed.");
        assert_eq!(stem("Trip plan.md"), "Trip plan");
    }
}
