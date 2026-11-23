//! **Open**: one way in for every file Focus shows. A PDF opens as a PDF
//! note. An image makes a new note space holding it, and a Markdown or
//! text file a new note page from it, each named after the file. The new
//! tab page's **Open**, the notes bar's `+`, a drop on the window, and
//! Explorer's **Open with** all come here.

use std::path::{Path, PathBuf};

use focus_model::{
    CanvasNodeSpec, CanvasSpec, Document, ImportNote, parse_canvas_markdown, parse_markdown_report,
};
use gpui::{App, Entity, Window, WindowTextSystem};

use crate::clock::Clock;
use crate::editor::{canvas_image_width, measure_box};
use crate::images::Images;
use crate::pdf::{PdfAnswer, PdfNotice};
use crate::platform::{self, FileKind};
use crate::replay::probing;
use crate::shell::AppLibrary;

/// The dialog's list of kinds: everything Focus opens first, then each
/// kind alone.
const KINDS: &[FileKind] = &[
    (
        "Files Focus opens",
        "*.pdf;*.png;*.jpg;*.jpeg;*.jfif;*.gif;*.webp;*.bmp;*.md;*.markdown;*.txt",
    ),
    ("PDFs", "*.pdf"),
    ("Images", "*.png;*.jpg;*.jpeg;*.jfif;*.gif;*.webp;*.bmp"),
    ("Markdown and text", "*.md;*.markdown;*.txt"),
];

const IMAGES: [&str; 7] = ["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp"];
const TEXTS: [&str; 3] = ["md", "markdown", "txt"];

/// The largest Markdown or text file Focus opens, so a huge log can't
/// freeze the window it lands in.
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
/// How many of the import's notes the notice names before "and n more".
const NOTES_SHOWN: usize = 4;

/// What Focus makes of a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Pdf,
    Image,
    Text,
}

/// The kind of `path` by its extension, or `None` for a file Focus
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
    } else {
        None
    }
}

/// **Browse files...** and **Open a file...**: the open dialog, listing
/// only what Focus opens, then each file picked opens in its own tab. A
/// replay never opens the dialog; it answers with a `pdf` answer step.
pub fn pick_and_open(library: Entity<AppLibrary>, window: &mut Window, cx: &mut App) {
    if let Some(answer) = cx.global_mut::<PdfAnswer>().0.take() {
        match answer {
            Ok(path) => open_paths(vec![path], library, cx),
            Err(error) => say(format!("The file wasn't opened: {error}"), cx),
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
        Ok(Ok(paths)) => cx.update(|cx| open_paths(paths, library, cx)),
        Ok(Err(error)) => cx.update(|cx| say(format!("The open dialog failed: {error}"), cx)),
        Err(_) => {}
    })
    .detach();
}

/// Opens each of `paths` as its kind says. A file Focus doesn't open gets
/// a notice and opens nothing.
pub fn open_paths(paths: Vec<PathBuf>, library: Entity<AppLibrary>, cx: &mut App) {
    let mut refused = vec![];
    for path in paths {
        match kind_of(&path) {
            Some(Kind::Pdf) => crate::pdf::open_path(path, false, library.clone(), cx),
            Some(Kind::Image) => open_image(path, library.clone(), cx),
            Some(Kind::Text) => open_text(path, library.clone(), cx),
            None => refused.push(file_name(&path)),
        }
    }
    if !refused.is_empty() {
        say(
            format!(
                "Focus opens PDFs, images, and Markdown or text files, so it didn't open {}.",
                refused.join(", ")
            ),
            cx,
        );
    }
}

/// Stores the image and makes a note space holding it at its own size, up
/// to a box's widest, named after the file.
fn open_image(path: PathBuf, library: Entity<AppLibrary>, cx: &mut App) {
    let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
        return;
    };
    let name = file_name(&path);
    let stored = cx.background_executor().spawn(async move {
        let bytes = focus_store::read_image_file(&path).map_err(put_error)?;
        store.put(&bytes).map_err(put_error)
    });
    cx.spawn(async move |cx| {
        let stored = stored.await;
        cx.update(|cx| {
            let image = match stored {
                Ok(image) => image,
                Err(error) => return say(format!("{name} can't be opened: {error}."), cx),
            };
            let spec = CanvasSpec {
                nodes: vec![CanvasNodeSpec {
                    key: None,
                    x: 0.,
                    y: 0.,
                    width: canvas_image_width(image),
                    border: None,
                    markdown: String::new(),
                    layer: None,
                    image: Some(image),
                    alt: String::new(),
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
                say(format!("{name} can't be opened as a note space."), cx);
            }
        });
    })
    .detach();
}

/// Reads a Markdown or text file into a new note page through the
/// importer the Local AI tools use, and says what it couldn't keep. A
/// `.txt` file keeps each of its lines a line of its own.
fn open_text(path: PathBuf, library: Entity<AppLibrary>, cx: &mut App) {
    let name = file_name(&path);
    let plain = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
    let read = cx.background_executor().spawn(async move {
        let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_TEXT_BYTES {
            return Err("it is larger than 4 MB, the most Focus opens as a note".to_owned());
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text
            .strip_prefix('\u{feff}')
            .unwrap_or(&text)
            .replace("\r\n", "\n");
        Ok(match plain {
            true => (parse_canvas_markdown(&text), vec![]),
            false => parse_markdown_report(&text),
        })
    });
    cx.spawn(async move |cx| {
        let parsed = read.await;
        cx.update(|cx| {
            let (blocks, notes) = match parsed {
                Ok(parsed) => parsed,
                Err(error) => return say(format!("{name} can't be opened: {error}."), cx),
            };
            let now = Clock::now(cx);
            library.update(cx, |library, cx| {
                library.import_page(Some(&stem(&name)), blocks, now);
                cx.notify();
            });
            if let Some(line) = changed_line(&name, &notes) {
                say(line, cx);
            }
        });
    })
    .detach();
}

/// The notice for what an import changed, or `None` when it kept all.
fn changed_line(name: &str, notes: &[ImportNote]) -> Option<String> {
    if notes.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = notes
        .iter()
        .take(NOTES_SHOWN)
        .map(|note| {
            format!(
                "line {}: {} became {}",
                note.line, note.construct, note.became
            )
        })
        .collect();
    if notes.len() > NOTES_SHOWN {
        parts.push(format!("and {} more", notes.len() - NOTES_SHOWN));
    }
    Some(format!(
        "Opened {name}. Focus has no place for some of it, so it changed: {}.",
        parts.join("; ")
    ))
}

/// Why an image wasn't stored, in words.
fn put_error(error: focus_store::PutError) -> String {
    match error {
        focus_store::PutError::NotAnImage => "it isn't a PNG, JPEG, GIF, WebP, or BMP image".into(),
        focus_store::PutError::TooLarge => "the image is too large".into(),
        focus_store::PutError::Io(error) => error.to_string(),
    }
}

/// Puts `text` in the window's notice line.
fn say(text: String, cx: &mut App) {
    cx.global_mut::<PdfNotice>().0 = Some(text);
    cx.refresh_windows();
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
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
        assert_eq!(kind_of(Path::new("song.mp3")), None);
        assert_eq!(kind_of(Path::new("README")), None);
    }

    #[test]
    fn the_notice_names_what_changed_and_counts_the_rest() {
        let note = |line| ImportNote {
            line,
            construct: "table",
            became: "a code block".into(),
        };
        assert_eq!(changed_line("a.md", &[]), None);
        let line = changed_line("a.md", &(1..=6).map(note).collect::<Vec<_>>()).unwrap();
        assert!(line.starts_with("Opened a.md."));
        assert!(line.contains("line 1: table became a code block"));
        assert!(line.ends_with("and 2 more."));
        assert_eq!(stem("Trip plan.md"), "Trip plan");
    }
}
