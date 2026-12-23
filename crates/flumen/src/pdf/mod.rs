//! PDF notes: opening a file linked or kept, the PDFium thread, the pane
//! that shows one, and the copies Flumen keeps.

pub mod annots;
#[cfg(test)]
mod annots_tests;
pub mod engine;
#[cfg(test)]
mod file_tests;
#[cfg(test)]
mod make;
pub mod marks;
pub mod replay;
#[cfg(test)]
mod tests;
pub mod view;

use crate::i18n::tr;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flumen_model::{Added, ImageHash, PdfSeen, SpaceId};
use flumen_store::{PdfStore, Writer, hash_bytes};
use gpui::{
    App, Entity, Global, InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};

pub use engine::Engine;
pub use view::{HERO, HERO_TITLE, HERO_TITLE_LINE, PdfView, bind_keys};

use crate::clock::Clock;
use crate::keys;
use crate::platform::PathAnswer;
use crate::replay::{probe, probing};
use crate::shell::AppLibrary;
use crate::theme::Theme;

/// The copies Flumen keeps, in `<data>/pdfs`, and the keeps under way.
#[derive(Clone)]
pub struct PdfFiles(pub PdfStore, pub Claims);

impl Global for PdfFiles {}

impl PdfFiles {
    pub fn new(store: PdfStore) -> PdfFiles {
        PdfFiles(store, Claims::default())
    }

    /// Deletes the copy of `hash`, unless a note keeps it, by `kept`, the
    /// library's kept hashes read just now on the main thread, or a keep of
    /// those bytes is under way. True when it deleted.
    pub fn remove_unkept(&self, hash: ImageHash, kept: &BTreeSet<ImageHash>) -> io::Result<bool> {
        let claims = self.1.lock();
        if kept.contains(&hash) || claims.get(&hash).is_some_and(|n| *n > 0) {
            return Ok(false);
        }
        self.0.remove(hash)?;
        Ok(true)
    }
}

/// The copies being kept right now: stored, or about to be, by a thread
/// whose note doesn't name them yet. A copy with a claim is never deleted,
/// so a keep of bytes whose last note just let go can't lose its file.
#[derive(Clone, Default)]
pub struct Claims(Arc<Mutex<HashMap<ImageHash, usize>>>);

impl Claims {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ImageHash, usize>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Claims `hash` until the claim drops. Take it before `put`, and drop
    /// it once the library names the copy.
    pub fn claim(&self, hash: ImageHash) -> Claim {
        *self.lock().entry(hash).or_insert(0) += 1;
        Claim {
            claims: self.clone(),
            hash,
        }
    }
}

/// One keep under way, until it drops.
pub struct Claim {
    claims: Claims,
    hash: ImageHash,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut claims = self.claims.lock();
        if let Some(n) = claims.get_mut(&self.hash) {
            *n -= 1;
            if *n == 0 {
                claims.remove(&self.hash);
            }
        }
    }
}

/// The writer, so a copy's file goes only once the change that let it go
/// has committed.
#[derive(Clone)]
pub struct PdfWriter(pub Writer);

impl Global for PdfWriter {}

/// What a replay answers the next PDF picker with.
#[derive(Default)]
pub struct PdfAnswer(pub Option<PathAnswer>);

impl Global for PdfAnswer {}

/// A line the app shows over the content until it is dismissed, such as a
/// PDF that would not open.
#[derive(Default)]
pub struct PdfNotice(pub Option<Notice>);

impl Global for PdfNotice {}

/// What the notice line says: one short line, and what **Show** lists
/// under it, and room for one button that acts on what it says.
#[derive(Clone)]
pub struct Notice {
    pub line: String,
    /// What Show lists, one line each. Empty shows no Show.
    pub details: Vec<String>,
    /// Whether the list is open.
    pub open: bool,
    /// A button after Show, which closes the notice once pressed.
    pub action: Option<NoticeAction>,
    /// The note it was raised for, such as the one a file just opened as:
    /// it shows only while that note holds the keys, and comes back with
    /// it. `None` shows over every tab.
    pub note: Option<SpaceId>,
}

/// The notice's one button: its words and what a press does.
#[derive(Clone)]
pub struct NoticeAction {
    pub label: SharedString,
    pub run: Rc<dyn Fn(&mut App)>,
}

impl Notice {
    /// A notice of one line alone.
    pub fn line(line: impl Into<String>) -> Notice {
        Notice {
            line: line.into(),
            details: vec![],
            open: false,
            action: None,
            note: None,
        }
    }

    /// The notice, shown only while `note` holds the keys.
    pub fn for_note(self, note: SpaceId) -> Notice {
        Notice {
            note: Some(note),
            ..self
        }
    }

    /// The notice with `details` for Show to list.
    pub fn with_details(self, details: Vec<String>) -> Notice {
        Notice { details, ..self }
    }
}

/// The most lines Show lists; the rest are counted.
const DETAILS_SHOWN: usize = 12;

/// Puts `notice` in the window's notice line.
pub fn say(notice: Notice, cx: &mut App) {
    cx.global_mut::<PdfNotice>().0 = Some(notice);
    cx.refresh_windows();
}

/// The data folder, where a second launch leaves the files it was asked
/// to open.
pub struct PdfDataDir(pub PathBuf);

impl Global for PdfDataDir {}

pub fn init(data_dir: &Path, writer: Writer, cx: &mut App) {
    cx.set_global(PdfDataDir(data_dir.to_owned()));
    cx.set_global(Engine::start());
    cx.set_global(PdfFiles::new(PdfStore::new(data_dir.join("pdfs"))));
    cx.set_global(PdfWriter(writer));
    cx.set_global(PdfAnswer::default());
    cx.set_global(PdfNotice::default());
}

/// The largest PDF Flumen opens. A bigger file is refused before anything
/// reads it, since it is held whole in memory while it is open.
pub const MAX_PDF_BYTES: u64 = 500 * 1024 * 1024;

/// The error `read_file` gives a file over `MAX_PDF_BYTES`.
fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        tr("it is larger than 500 MB, the most Flumen opens"),
    )
}

/// Reads a file whole: its bytes, their hash, and when it was last
/// written. The page count comes once PDFium opens it. A file over
/// `MAX_PDF_BYTES` is refused with `ErrorKind::FileTooLarge`, also one that
/// grows past it while it is read.
pub fn read_file(path: &Path) -> io::Result<(PdfSeen, Vec<u8>)> {
    read_file_within(path, MAX_PDF_BYTES)
}

fn read_file_within(path: &Path, limit: u64) -> io::Result<(PdfSeen, Vec<u8>)> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    let modified = meta
        .modified()
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map(|at| at.as_millis() as i64);
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let seen = PdfSeen {
        path: full.to_string_lossy().into_owned(),
        hash: hash_bytes(&bytes),
        size: bytes.len() as u64,
        modified,
        pages: 0,
    };
    Ok((seen, bytes))
}

/// Asks for a PDF with the system's open dialog, or takes what a replay
/// answered. A replay never opens a real dialog.
pub fn pick_pdf(_window: &mut Window, cx: &mut App) -> gpui::Task<Option<PathAnswer>> {
    if let Some(answer) = cx.global_mut::<PdfAnswer>().0.take() {
        return gpui::Task::ready(Some(answer));
    }
    if probing(cx) {
        eprintln!("replay: the PDF picker opens only after a pdf answer step");
        return gpui::Task::ready(None);
    }
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr("Open").into()),
    });
    cx.spawn(async move |_| match picked.await {
        Ok(Ok(Some(paths))) => paths.into_iter().next().map(Ok),
        Ok(Ok(None)) | Err(_) => None,
        Ok(Err(error)) => Some(Err(error.to_string())),
    })
}

/// Whether a path names a PDF, by its extension, as a drop and Open with
/// pass them.
pub fn is_pdf(path: &Path) -> bool {
    engine::looks_like_pdf(path)
}

/// Opens a PDF from the disk in a tab: linked, or with `keep` copied into
/// Flumen first. A file that won't open, such as one with a password, makes
/// no note and says why.
pub fn open_path(path: PathBuf, keep: bool, library: Entity<AppLibrary>, cx: &mut App) {
    let engine = cx.global::<Engine>().clone();
    let files = cx.global::<PdfFiles>().clone();
    PdfReport::open_asked(cx);
    let opening = cx.background_executor().spawn(async move {
        let (mut seen, bytes) = read_file(&path).map_err(|error| {
            trf!(
                "{file} can’t be read: {error}",
                file = path.display(),
                error = error
            )
        })?;
        // Only a keep needs the bytes once PDFium has them.
        let to_keep = keep.then(|| bytes.clone());
        let (key, answer) = engine.open(bytes);
        let opened = answer.recv_blocking();
        match opened {
            Ok(Ok(pages)) => seen.pages = pages.len() as u32,
            Ok(Err(failed)) => {
                engine.close(key);
                return Err(trf!(
                    "{file} can’t be opened. {why}",
                    file = file_name(&path),
                    why = failed.message()
                ));
            }
            Err(_) => {
                engine.close(key);
                return Err("PDFium stopped.".into());
            }
        }
        let mut claim = None;
        if let Some(bytes) = to_keep {
            claim = Some(files.1.claim(seen.hash));
            if let Err(error) = files.0.put(seen.hash, &bytes) {
                engine.close(key);
                return Err(trf!("Flumen couldn’t keep a copy: {error}", error = error));
            }
        }
        Ok((seen, key, claim))
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| match opened {
            Ok((seen, key, claim)) => {
                let now = Clock::now(cx);
                let added = library.update(cx, |library, cx| {
                    let added = library.add_pdf(seen, keep, now);
                    cx.notify();
                    added
                });
                // The note names the copy now, so it may let go.
                drop(claim);
                // The text goes to the store from the document opened here,
                // so closing the tab early can't lose it.
                match added {
                    Added::New(id) | Added::Existing { id, changed: true } => {
                        index_text(id, key, library, cx);
                    }
                    Added::Existing { .. } => cx.global::<Engine>().close(key),
                }
                PdfReport::added(cx, added);
            }
            Err(message) => {
                PdfReport::refused(cx, &message);
                say(Notice::line(message), cx);
            }
        });
    })
    .detach();
}

/// Reads every page's text from the open document `key` on the PDFium
/// thread, after any render waiting there, hands it to the store, and
/// closes the document.
fn index_text(space: SpaceId, key: engine::DocKey, library: Entity<AppLibrary>, cx: &mut App) {
    let engine = cx.global::<Engine>().clone();
    let answer = engine.all_text(key);
    cx.spawn(async move |cx| {
        let text = answer.recv().await;
        engine.close(key);
        if let Ok(Ok(pages)) = text {
            cx.update(|cx| {
                library.update(cx, |library, _| library.index_pdf_text(space, pages));
            });
        }
    })
    .detach();
}

/// Whether two paths name one file: the same volume and file index when
/// both are there, so a hard link, a junction, or a mapped drive is caught
/// too, or else as Windows compares their spellings.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    if let (Some(x), Some(y)) = (file_identity(a), file_identity(b)) {
        return x == y;
    }
    let full = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
    flumen_model::same_path(&full(a).to_string_lossy(), &full(b).to_string_lossy())
}

/// The volume serial number and file index of the file at `path`, which
/// every name of one file shares. `None` when it can't be opened.
fn file_identity(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = std::fs::File::open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((info.dwVolumeSerialNumber, index))
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// **Keep a copy in Flumen** on a linked PDF: its file is copied into the
/// data folder by its hash, and the note opens the copy from then on.
pub fn keep_copy(space: SpaceId, library: Entity<AppLibrary>, cx: &mut App) {
    let Some(file) = library.read(cx).pdf(space).cloned() else {
        return;
    };
    let files = cx.global::<PdfFiles>().clone();
    let copying = cx.background_executor().spawn(async move {
        let (mut seen, bytes) = read_file(Path::new(file.path())).map_err(|e| e.to_string())?;
        let claim = files.1.claim(seen.hash);
        files.0.put(seen.hash, &bytes).map_err(|e| e.to_string())?;
        seen.pages = file.pages();
        Ok::<_, String>((seen, claim))
    });
    cx.spawn(async move |cx| {
        let copied = copying.await;
        cx.update(|cx| match copied {
            Ok((seen, claim)) => {
                library.update(cx, |library, cx| {
                    let _ = library.keep_pdf_copy(space, seen);
                    cx.notify();
                });
                drop(claim);
            }
            Err(error) => {
                say(
                    Notice::line(trf!("Flumen couldn’t keep a copy: {error}", error = error)),
                    cx,
                );
            }
        });
    })
    .detach();
}

/// Deletes a copy's file once everything sent before has committed, so the
/// file never goes while a row could still name it. The flush can take a
/// while, so once it is done the main thread checks again that no note
/// keeps the bytes and no keep of them is under way: opening the same file
/// with **Keep** in that gap reuses the copy, which then stays.
pub fn remove_copy_file(hash: ImageHash, library: Entity<AppLibrary>, cx: &mut App) {
    let files = cx.global::<PdfFiles>().clone();
    let writer = cx.global::<PdfWriter>().0.clone();
    let flushed = cx
        .background_executor()
        .spawn(async move { writer.flush(Duration::from_secs(10)).is_ok() });
    cx.spawn(async move |cx| {
        if !flushed.await {
            return;
        }
        cx.update(|cx| {
            let kept = library.read(cx).kept_hashes();
            let _ = files.remove_unkept(hash, &kept);
        });
    })
    .detach();
}

/// The quiet line over the content while a PDF couldn't open or a file
/// opened with changes: its line, **Show** when it has more to list, its
/// one button when it has one, and the close button. Show opens the list
/// under the line. A notice raised for a note shows only while `keyed`,
/// the note that holds the keys, is that note.
pub fn notice_bar(
    theme: &Theme,
    keyed: Option<SpaceId>,
    cx: &mut App,
) -> Option<impl IntoElement + use<>> {
    let notice = cx.global::<PdfNotice>().0.clone()?;
    if notice.note.is_some_and(|note| keyed != Some(note)) {
        return None;
    }
    let hover = theme.hover;
    let button = |id: &'static str, label: SharedString, theme: &Theme| {
        keys::tab_stop(div().id(id), Role::Button, label.clone(), theme)
            .relative()
            .px(px(8.))
            .py(px(1.))
            .rounded(px(4.))
            .border_1()
            .border_color(theme.border)
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .child(label)
            .child(probe(id, 0))
    };
    let show = (!notice.details.is_empty()).then(|| {
        let label = if notice.open { tr("Hide") } else { tr("Show") };
        button("pdf-app-notice-show", label.into(), theme).on_click(|_, _, cx| {
            if let Some(notice) = &mut cx.global_mut::<PdfNotice>().0 {
                notice.open = !notice.open;
            }
            cx.refresh_windows();
        })
    });
    let action = notice.action.clone().map(|action| {
        let run = action.run.clone();
        button("pdf-app-notice-action", action.label.clone(), theme).on_click(move |_, _, cx| {
            cx.global_mut::<PdfNotice>().0 = None;
            run(cx);
            cx.refresh_windows();
        })
    });
    let list = notice.open.then(|| {
        let more = notice.details.len().saturating_sub(DETAILS_SHOWN);
        div()
            .relative()
            .flex()
            .flex_col()
            .pb(px(6.))
            .px(px(16.))
            .text_size(px(12.))
            .text_color(theme.muted)
            .children(
                notice
                    .details
                    .iter()
                    .take(DETAILS_SHOWN)
                    .map(|line| div().child(line.clone())),
            )
            .when(more > 0, |list| {
                list.child(div().child(trn!("and {count} more", "and {count} more", more)))
            })
            .child(probe("pdf-app-notice-details", 0))
    });
    let line = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(16.))
        .py(px(6.))
        .child(
            crate::ui::says(div().id("pdf-app-notice-text"), notice.line.clone())
                .flex_1()
                .child(notice.line.clone()),
        )
        .child(probe("pdf-app-notice", 0))
        .children(show)
        .children(action)
        .child(
            keys::tab_stop(
                div().id("pdf-app-notice-close"),
                Role::Button,
                tr("Dismiss"),
                theme,
            )
            .relative()
            .size(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_color(theme.ink_3)
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .on_click(|_, _, cx| {
                cx.global_mut::<PdfNotice>().0 = None;
                cx.refresh_windows();
            })
            .child(crate::ui::glyph(
                crate::editor::icons::CLOSE,
                crate::ui::ICON_SM,
            ))
            .child(probe("pdf-app-notice-close", 0)),
        );
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .bg(theme.chrome)
            .border_b_1()
            .border_color(theme.border)
            .text_size(px(13.))
            .child(line)
            .children(list),
    )
}

// ---- Open with -----------------------------------------------------------

/// Where a second launch leaves the files it was asked to open, for the
/// running Flumen to pick up when the launch wakes it.
fn requests_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("open-requests")
}

/// A second launch's `flumen.exe <file>`: writes the file's path for the
/// running Flumen, which a wake then reads.
pub fn post_open_requests(data_dir: &Path, paths: &[PathBuf]) {
    let dir = requests_dir(data_dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    for (n, path) in paths.iter().enumerate() {
        let full = std::path::absolute(path).unwrap_or_else(|_| path.clone());
        let name = format!("{stamp}-{}-{n}.txt", std::process::id());
        let part = dir.join(format!("{name}.part"));
        if std::fs::write(&part, full.to_string_lossy().as_bytes()).is_ok() {
            let _ = std::fs::rename(&part, dir.join(name));
        }
    }
}

/// Opens the files the command line named, and any a second launch left,
/// as **Open** does: a PDF as a PDF note, an image or a Markdown or text
/// file as a new note. Anything else gets a notice.
pub fn open_on_launch(mut paths: Vec<PathBuf>, library: Entity<AppLibrary>, cx: &mut App) {
    let dir = cx.global::<PdfDataDir>().0.clone();
    paths.extend(take_open_requests(&dir));
    if !paths.is_empty() {
        crate::open_file::open_paths(paths, library, cx);
    }
}

/// A second launch woke this Flumen: opens what it asked for.
pub fn open_requested(library: Entity<AppLibrary>, cx: &mut App) {
    open_on_launch(vec![], library, cx);
}

/// The files second launches asked to open, oldest first, each taken once.
pub fn take_open_requests(data_dir: &Path) -> Vec<PathBuf> {
    let dir = requests_dir(data_dir);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    let mut names: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    names.sort();
    let mut paths = vec![];
    for name in names {
        if let Ok(text) = std::fs::read_to_string(&name) {
            let text = text.trim();
            if !text.is_empty() {
                paths.push(PathBuf::from(text));
            }
        }
        let _ = std::fs::remove_file(&name);
    }
    paths
}

// ---- Report ------------------------------------------------------------

/// `--report-pdf`: what the PDF panes did, printed when the app quits, for
/// `scripts/check-pdfs.ps1` and `scripts/measure-pdfs.ps1`.
#[derive(Default)]
pub struct PdfReport {
    lines: Vec<String>,
    /// The worst and every frame's own work in a PDF pane since the last
    /// scroll began, in microseconds.
    frames: Vec<u64>,
    scrolling: bool,
    /// The last render's own work, which its paint adds to.
    render_us: u64,
    asked_at: Option<std::time::Instant>,
    renders: Vec<u64>,
    /// The most bytes of drawn pages one pane held at a time.
    most_held: usize,
    /// Whether the page label shows, how often a pane painted, and how
    /// often it had when the label last went.
    label: bool,
    paints: usize,
    paints_at_label: Option<usize>,
    /// The pane's state when the app quit, set by the shell.
    pub views: Vec<String>,
}

impl Global for PdfReport {}

impl PdfReport {
    fn with(cx: &mut App, f: impl FnOnce(&mut PdfReport)) {
        if cx.has_global::<PdfReport>() {
            f(cx.global_mut::<PdfReport>());
        }
    }

    fn open_asked(cx: &mut App) {
        Self::with(cx, |r| r.asked_at = Some(std::time::Instant::now()));
    }

    fn added(cx: &mut App, added: Added) {
        Self::with(cx, |r| {
            let (kind, changed) = match added {
                Added::New(_) => ("new", false),
                Added::Existing { changed, .. } => ("existing", changed),
            };
            r.lines
                .push(format!("pdf-added kind={kind} changed={changed}"));
        });
    }

    fn refused(cx: &mut App, message: &str) {
        Self::with(cx, |r| r.lines.push(format!("pdf-refused {message:?}")));
    }

    pub(crate) fn first_page(cx: &mut App, since_view: Duration) {
        Self::with(cx, |r| {
            let since_asked = r
                .asked_at
                .take()
                .map_or(-1., |at| at.elapsed().as_secs_f64() * 1000.);
            r.lines.push(format!(
                "pdf-first-page view-ms={:.1} open-ms={since_asked:.1}",
                since_view.as_secs_f64() * 1000.
            ));
        });
    }

    pub(crate) fn rendered(cx: &mut App, took: Duration) {
        Self::with(cx, |r| r.renders.push(took.as_micros() as u64));
    }

    /// A pane holds this many bytes of drawn pages.
    pub(crate) fn holds(cx: &mut App, bytes: usize) {
        Self::with(cx, |r| r.most_held = r.most_held.max(bytes));
    }

    /// The page a pane is at changed, both from 1, and whether the bar with
    /// its number is in full view.
    pub(crate) fn page_shown(cx: &mut App, page: usize, count: usize, shown: bool) {
        Self::with(cx, |r| {
            r.lines
                .push(format!("pdf-page page={page} of={count} shown={shown}"))
        });
    }

    /// One frame of a pane's page bar: the page its label shows, if it
    /// does, whether the bar's own number painted in view with it, and how
    /// long ago the pages moved.
    pub(crate) fn label(cx: &mut App, page: Option<usize>, twice: bool, since: Option<Duration>) {
        Self::with(cx, |r| {
            if twice {
                r.lines.push("pdf-label twice".into());
            }
            if r.label == page.is_some() {
                return;
            }
            r.label = page.is_some();
            r.paints_at_label = page.is_none().then_some(r.paints);
            let since = since.unwrap_or_default().as_millis();
            r.lines.push(match page {
                Some(page) => format!("pdf-label shown=true page={page}"),
                None => format!("pdf-label shown=false moved-ms-ago={since}"),
            });
        });
    }

    /// `Enter` in the page field: what was typed, the page it went to, and
    /// how far down the pane that page's top is.
    pub(crate) fn went(cx: &mut App, typed: &str, to: Option<(usize, f32)>) {
        Self::with(cx, |r| {
            let to = match to {
                Some((page, top)) => format!("page={page} top={top:.0}"),
                None => "page=-".into(),
            };
            r.lines.push(format!("pdf-went typed={typed:?} {to}"))
        });
    }

    pub(crate) fn zoomed(cx: &mut App, zoom: f32, fit: bool) {
        Self::with(cx, |r| {
            r.lines.push(format!("pdf-zoom zoom={zoom:.3} fit={fit}"))
        });
    }

    pub(crate) fn scrolled(cx: &mut App) {
        Self::with(cx, |r| r.scrolling = true);
    }

    /// A PDF pane's render, which its paint finishes.
    pub(crate) fn frame_work(cx: &mut App, took: Duration) {
        Self::with(cx, |r| r.render_us = took.as_micros() as u64);
    }

    /// A PDF pane's paint: with its render, one frame's own work.
    pub(crate) fn painted(cx: &mut App, took: Duration) {
        Self::with(cx, |r| {
            r.paints += 1;
            if r.scrolling {
                r.frames.push(r.render_us + took.as_micros() as u64);
            }
        });
    }

    pub(crate) fn picked(cx: &mut App, picked: Option<String>) {
        Self::with(cx, |r| {
            r.lines
                .push(format!("pdf-picked {}", picked.as_deref().unwrap_or("-")))
        });
    }

    pub(crate) fn marked(cx: &mut App, kind: flumen_model::MarkupKind, count: usize) {
        Self::with(cx, |r| {
            r.lines
                .push(format!("pdf-marked kind={} count={count}", kind.key()))
        });
    }

    pub(crate) fn saved(cx: &mut App, hash: ImageHash) {
        Self::with(cx, |r| {
            r.lines.push(format!("pdf-saved hash={}", hash.to_hex()))
        });
    }

    pub(crate) fn selected(cx: &mut App, text: &str) {
        Self::with(cx, |r| r.lines.push(format!("pdf-selected {text:?}")));
    }

    pub(crate) fn copied(cx: &mut App, text: &str) {
        Self::with(cx, |r| r.lines.push(format!("pdf-copied {text:?}")));
    }

    pub(crate) fn found(cx: &mut App, query: &str, count: usize) {
        Self::with(cx, |r| {
            r.lines
                .push(format!("pdf-find query={query:?} matches={count}"))
        });
    }

    pub(crate) fn match_shown(cx: &mut App, query: &str, page: u32) {
        Self::with(cx, |r| {
            r.lines
                .push(format!("pdf-match query={query:?} page={page}"))
        });
    }

    pub(crate) fn located(cx: &mut App, located: Option<flumen_model::Located>) {
        Self::with(cx, |r| r.lines.push(format!("pdf-locate {located:?}")));
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines = self.lines.clone();
        let mut frames = self.frames.clone();
        frames.sort_unstable();
        let at = |q: f64| {
            frames
                .get(((frames.len() as f64 - 1.) * q).round() as usize)
                .map_or(0., |us| *us as f64 / 1000.)
        };
        lines.push(format!(
            "pdf-frames count={} worst-ms={:.2} p95-ms={:.2} median-ms={:.2}",
            frames.len(),
            at(1.),
            at(0.95),
            at(0.5)
        ));
        let mut renders = self.renders.clone();
        renders.sort_unstable();
        lines.push(format!(
            "pdf-renders count={} worst-ms={:.1} most-held-mb={:.1}",
            renders.len(),
            renders.last().map_or(0., |us| *us as f64 / 1000.),
            self.most_held as f64 / 1_048_576.
        ));
        if let Some(at) = self.paints_at_label {
            lines.push(format!("pdf-label-idle paints={}", self.paints - at));
        }
        lines.extend(self.views.iter().cloned());
        lines
    }
}
