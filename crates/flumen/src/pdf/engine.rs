//! PDFium on a thread of its own. PDFium is not thread-safe, so one thread
//! owns the library and every open document, and the app sends it jobs.
//! Nothing here runs on the main thread, and a panic inside a job fails that
//! job alone: its PDF shows an error page and the app keeps running.

use crate::i18n::tr;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::Global;
use pdfium_render::prelude::*;

use super::annots::{self, Annot, Foreign, PageFrame, Scanned};

/// One open document on the PDFium thread.
pub type DocKey = u64;

/// A page's size in PDF points, a 72nd of an inch, as it shows: its
/// rotation applied.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub enum OpenFailed {
    /// The PDF asks for a password, which Flumen doesn't take.
    Password,
    /// PDFium could not read it.
    Broken(String),
    /// [`LIBRARY`] is missing or would not load.
    NoPdfium(String),
}

impl OpenFailed {
    pub fn message(&self) -> String {
        match self {
            OpenFailed::Password => {
                tr("This PDF is protected by a password, which Flumen can’t open.").into()
            }
            OpenFailed::Broken(reason) => trf!("This PDF can’t be read. {reason}", reason = reason),
            OpenFailed::NoPdfium(reason) => trf!(
                "PDFs can’t open because PDFium is missing. {reason} \
                 In a build from source, run scripts/fetch-pdfium.ps1.",
                reason = reason
            ),
        }
    }
}

/// One character of a page's text and its box, in points from the page's
/// top-left corner.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextChar {
    pub c: char,
    /// Left, top, right, bottom. A character PDFium made up, such as the
    /// line break between two lines, has an empty box.
    pub rect: [f32; 4],
}

impl TextChar {
    pub fn has_box(&self) -> bool {
        self.rect[2] > self.rect[0] && self.rect[3] > self.rect[1]
    }
}

/// A rendered page: BGRA pixels, as GPUI's images take them.
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub took: Duration,
}

/// What the view asks to render: a page at a width in device pixels.
pub type Want = (u32, u32);

/// The renders a view still wants. A render nobody wants by the time the
/// thread reaches it is skipped, so scrolling past pages costs nothing.
pub type Wanted = Arc<Mutex<HashSet<Want>>>;

/// The pages a view shows now. A read of a page's text or annotations that
/// is asked for with it is skipped once the page has gone by, as a render
/// nobody wants is.
pub type InView = Arc<Mutex<std::ops::Range<u32>>>;

/// What a job answers when its page went out of view before its turn. The
/// view asks again if the page is back by then.
pub const SKIPPED: &str = "skipped";

/// Whether `page` is still in the view that asked, if a view did.
fn still_in_view(in_view: &Option<InView>, page: u32) -> bool {
    in_view.as_ref().is_none_or(|pages| {
        pages
            .lock()
            .map(|pages| pages.contains(&page))
            .unwrap_or(false)
    })
}

enum Job {
    Open {
        key: DocKey,
        bytes: Vec<u8>,
        reply: async_channel::Sender<Result<Vec<PageSize>, OpenFailed>>,
    },
    Render {
        key: DocKey,
        want: Want,
        wanted: Wanted,
        reply: async_channel::Sender<Result<Rendered, String>>,
    },
    Text {
        key: DocKey,
        page: u32,
        in_view: Option<InView>,
        reply: async_channel::Sender<Result<Vec<TextChar>, String>>,
    },
    /// Every page's text as a string, for search and Find. Runs only when no
    /// render waits.
    AllText {
        key: DocKey,
        reply: async_channel::Sender<Result<Vec<String>, String>>,
    },
    Close {
        key: DocKey,
    },
    /// Finds Flumen's annotations in a file's bytes and takes them out, with
    /// the other apps' dropped ones, for the view to show.
    Scan {
        bytes: Arc<Vec<u8>>,
        dropped: BTreeSet<String>,
        /// Leaves Flumen's annotations in, as the file's own.
        keep: bool,
        reply: async_channel::Sender<Result<Scanned, String>>,
    },
    /// Writes every mark into a new copy of a file's bytes.
    Write {
        bytes: Arc<Vec<u8>>,
        annots: Vec<Annot>,
        dropped: BTreeSet<String>,
        /// Keeps what Flumen wrote before, as the file's own.
        keep: bool,
        reply: async_channel::Sender<Result<Vec<u8>, String>>,
    },
    /// The other apps' annotations on a page of an open document, and the
    /// page's frame.
    Foreign {
        key: DocKey,
        page: u32,
        /// The deleted ones the document was opened without.
        dropped: BTreeSet<String>,
        in_view: Option<InView>,
        reply: async_channel::Sender<Result<(PageFrame, Vec<Foreign>), String>>,
    },
}

impl Job {
    fn urgent(&self) -> bool {
        !matches!(self, Job::AllText { .. })
    }
}

/// The handle every PDF view sends its jobs through.
#[derive(Clone)]
pub struct Engine {
    jobs: Sender<Job>,
    next: Arc<Mutex<DocKey>>,
}

impl Global for Engine {}

impl Engine {
    /// Starts the thread. PDFium loads on the thread at its first job, from
    /// `pdfium.dll` beside the exe, so an app that opens no PDF never loads
    /// it.
    pub fn start() -> Engine {
        let (jobs, inbox) = channel();
        std::thread::Builder::new()
            .name("flumen-pdfium".into())
            .spawn(move || run(inbox))
            .expect("spawning the PDFium thread");
        Engine {
            jobs,
            next: Arc::new(Mutex::new(0)),
        }
    }

    fn key(&self) -> DocKey {
        let mut next = self.next.lock().unwrap_or_else(|p| p.into_inner());
        *next += 1;
        *next
    }

    /// Opens a document from its bytes. The key names it in later jobs.
    pub fn open(
        &self,
        bytes: Vec<u8>,
    ) -> (
        DocKey,
        async_channel::Receiver<Result<Vec<PageSize>, OpenFailed>>,
    ) {
        let key = self.key();
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.jobs.send(Job::Open { key, bytes, reply });
        (key, answer)
    }

    pub fn render(
        &self,
        key: DocKey,
        want: Want,
        wanted: Wanted,
    ) -> async_channel::Receiver<Result<Rendered, String>> {
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.jobs.send(Job::Render {
            key,
            want,
            wanted,
            reply,
        });
        answer
    }

    /// A page's text, whenever its turn comes, or only while the page is in
    /// `in_view`.
    pub fn text(
        &self,
        key: DocKey,
        page: u32,
        in_view: Option<InView>,
    ) -> async_channel::Receiver<Result<Vec<TextChar>, String>> {
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.jobs.send(Job::Text {
            key,
            page,
            in_view,
            reply,
        });
        answer
    }

    pub fn all_text(&self, key: DocKey) -> async_channel::Receiver<Result<Vec<String>, String>> {
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.jobs.send(Job::AllText { key, reply });
        answer
    }

    pub fn close(&self, key: DocKey) {
        let _ = self.jobs.send(Job::Close { key });
    }

    pub fn scan(
        &self,
        bytes: Arc<Vec<u8>>,
        dropped: BTreeSet<String>,
        keep: bool,
    ) -> async_channel::Receiver<Result<Scanned, String>> {
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.jobs.send(Job::Scan {
            bytes,
            dropped,
            keep,
            reply,
        });
        answer
    }

    pub fn write(
        &self,
        bytes: Arc<Vec<u8>>,
        annots: Vec<Annot>,
        dropped: BTreeSet<String>,
        keep: bool,
    ) -> async_channel::Receiver<Result<Vec<u8>, String>> {
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.jobs.send(Job::Write {
            bytes,
            annots,
            dropped,
            keep,
            reply,
        });
        answer
    }

    pub fn foreign(
        &self,
        key: DocKey,
        page: u32,
        dropped: BTreeSet<String>,
        in_view: Option<InView>,
    ) -> async_channel::Receiver<Result<(PageFrame, Vec<Foreign>), String>> {
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.jobs.send(Job::Foreign {
            key,
            page,
            dropped,
            in_view,
            reply,
        });
        answer
    }
}

/// PDFium's file, as the build script puts it beside the exe.
pub const LIBRARY: &str = if cfg!(windows) {
    "pdfium.dll"
} else {
    "libpdfium.dylib"
};

/// Where [`LIBRARY`] is looked for: `FLUMEN_PDFIUM` when set, and beside
/// the exe. A test binary, which lives in `deps`, also looks one folder up,
/// where the build script put the copy beside the app; the app itself never
/// loads a DLL from outside its own folder. In a Mac's `Flumen.app` it is in
/// `Contents/Frameworks`, where a Mac app keeps its libraries.
pub fn pdfium_paths() -> Vec<PathBuf> {
    let mut paths = vec![];
    if let Some(path) = std::env::var_os("FLUMEN_PDFIUM") {
        paths.push(PathBuf::from(path));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        paths.push(dir.join(LIBRARY));
        #[cfg(target_os = "macos")]
        if dir.ends_with("Contents/MacOS") {
            paths.push(dir.with_file_name("Frameworks").join(LIBRARY));
        }
        #[cfg(test)]
        if dir.file_name().is_some_and(|name| name == "deps")
            && let Some(up) = dir.parent()
        {
            paths.push(up.join(LIBRARY));
        }
    }
    paths
}

fn bind() -> Result<Pdfium, String> {
    let mut tried = vec![];
    for path in pdfium_paths() {
        if !path.exists() {
            tried.push(format!("{} is missing", path.display()));
            continue;
        }
        match Pdfium::bind_to_library(&path) {
            Ok(bindings) => return Ok(Pdfium::new(bindings)),
            Err(error) => tried.push(format!("{}: {error:?}", path.display())),
        }
    }
    Err(tried.join("; "))
}

struct Thread {
    pdfium: Result<&'static Pdfium, String>,
    docs: HashMap<DocKey, PdfDocument<'static>>,
}

fn run(inbox: Receiver<Job>) {
    let mut thread = Thread {
        pdfium: Err(String::new()),
        docs: HashMap::new(),
    };
    let mut bound = false;
    // Urgent jobs in order; the slow text jobs wait for a moment with
    // nothing urgent to do.
    let mut urgent: VecDeque<Job> = VecDeque::new();
    let mut slow: VecDeque<Job> = VecDeque::new();
    let sort = |job: Job, urgent: &mut VecDeque<Job>, slow: &mut VecDeque<Job>| {
        if job.urgent() {
            urgent.push_back(job);
        } else {
            slow.push_back(job);
        }
    };
    loop {
        loop {
            match inbox.try_recv() {
                Ok(job) => sort(job, &mut urgent, &mut slow),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        if let Some(job) = urgent.pop_front().or_else(|| slow.pop_front()) {
            thread.serve(job, &mut bound);
            continue;
        }
        match inbox.recv() {
            Ok(job) => sort(job, &mut urgent, &mut slow),
            Err(_) => return,
        }
    }
}

impl Thread {
    fn serve(&mut self, job: Job, bound: &mut bool) {
        if !*bound && !matches!(job, Job::Close { .. }) {
            *bound = true;
            self.pdfium = bind().map(|pdfium| &*Box::leak(Box::new(pdfium)));
        }
        match job {
            Job::Open { key, bytes, reply } => {
                let pdfium = match &self.pdfium {
                    Ok(pdfium) => *pdfium,
                    Err(reason) => {
                        let _ = reply.try_send(Err(OpenFailed::NoPdfium(reason.clone())));
                        return;
                    }
                };
                let opened = catch_unwind(AssertUnwindSafe(|| {
                    let doc = pdfium
                        .load_pdf_from_byte_vec(bytes, None)
                        .map_err(open_failed)?;
                    let sizes = doc
                        .pages()
                        .page_sizes()
                        .map_err(|e| OpenFailed::Broken(format!("{e:?}")))?;
                    Ok((doc, sizes))
                }))
                .unwrap_or_else(|_| Err(OpenFailed::Broken("PDFium stopped on it.".into())));
                let answer = opened.map(|(doc, sizes)| {
                    self.docs.insert(key, doc);
                    sizes
                        .into_iter()
                        .map(|rect| PageSize {
                            width: page_side(rect.width().value),
                            height: page_side(rect.height().value),
                        })
                        .collect()
                });
                let _ = reply.try_send(answer);
            }
            Job::Render {
                key,
                want,
                wanted,
                reply,
            } => {
                let still = wanted
                    .lock()
                    .map(|wanted| wanted.contains(&want))
                    .unwrap_or(false);
                if !still || reply.is_closed() {
                    let _ = reply.try_send(Err(SKIPPED.into()));
                    return;
                }
                let answer = match self.docs.get(&key) {
                    Some(doc) => catch_unwind(AssertUnwindSafe(|| render(doc, want)))
                        .unwrap_or_else(|_| Err("PDFium stopped on this page.".into())),
                    None => Err("the document is closed".into()),
                };
                let _ = reply.try_send(answer);
            }
            Job::Text {
                key,
                page,
                in_view,
                reply,
            } => {
                if !still_in_view(&in_view, page) {
                    let _ = reply.try_send(Err(SKIPPED.into()));
                    return;
                }
                let answer = match self.docs.get(&key) {
                    Some(doc) => catch_unwind(AssertUnwindSafe(|| page_chars(doc, page)))
                        .unwrap_or_else(|_| Err("PDFium stopped on this page.".into())),
                    None => Err("the document is closed".into()),
                };
                let _ = reply.try_send(answer);
            }
            Job::AllText { key, reply } => {
                let answer = match self.docs.get(&key) {
                    Some(doc) => catch_unwind(AssertUnwindSafe(|| all_text(doc)))
                        .unwrap_or_else(|_| Err("PDFium stopped on this file's text.".into())),
                    None => Err("the document is closed".into()),
                };
                let _ = reply.try_send(answer);
            }
            Job::Close { key } => {
                self.docs.remove(&key);
            }
            Job::Scan {
                bytes,
                dropped,
                keep,
                reply,
            } => {
                let answer = match &self.pdfium {
                    Ok(pdfium) => catch_unwind(AssertUnwindSafe(|| {
                        annots::scan(pdfium, &bytes, &dropped, keep)
                    }))
                    .unwrap_or_else(|_| Err("PDFium stopped on this file.".into())),
                    Err(reason) => Err(reason.clone()),
                };
                let _ = reply.try_send(answer);
            }
            Job::Write {
                bytes,
                annots,
                dropped,
                keep,
                reply,
            } => {
                let answer = match &self.pdfium {
                    Ok(pdfium) => catch_unwind(AssertUnwindSafe(|| {
                        annots::write(pdfium, &bytes, &annots, &dropped, keep)
                    }))
                    .unwrap_or_else(|_| Err("PDFium stopped while writing.".into())),
                    Err(reason) => Err(reason.clone()),
                };
                let _ = reply.try_send(answer);
            }
            Job::Foreign {
                key,
                page,
                dropped,
                in_view,
                reply,
            } => {
                if !still_in_view(&in_view, page) {
                    let _ = reply.try_send(Err(SKIPPED.into()));
                    return;
                }
                let answer = match self.docs.get(&key) {
                    Some(doc) => catch_unwind(AssertUnwindSafe(|| {
                        let p = doc.pages().get(page as i32).map_err(|e| format!("{e:?}"))?;
                        Ok((annots::frame_of(&p), annots::foreign(&p, page, &dropped)))
                    }))
                    .unwrap_or_else(|_| Err("PDFium stopped on this page.".into())),
                    None => Err("the document is closed".into()),
                };
                let _ = reply.try_send(answer);
            }
        }
    }
}

fn open_failed(error: PdfiumError) -> OpenFailed {
    match error {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            OpenFailed::Password
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            OpenFailed::Broken(tr("It isn’t a PDF, or it is damaged.").into())
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::SecurityError) => {
            OpenFailed::Broken(tr("Its security settings don’t allow it.").into())
        }
        other => OpenFailed::Broken(format!("{other:?}")),
    }
}

/// The most pixels one page renders to, so a huge zoom can't ask for
/// gigabytes. Past it the page renders smaller and is scaled up.
pub const MAX_PAGE_PIXELS: u64 = 40_000_000;
/// The widest and tallest render, in pixels: the largest texture the GPU
/// paints, so anything bigger couldn't show anyway.
pub const MAX_SIDE: u32 = 16_384;

/// The size page `width` pixels wide and `aspect` times as tall renders
/// at: the same shape, shrunk until no side passes `MAX_SIDE` and the
/// whole stays within `MAX_PAGE_PIXELS`. Never zero on either side.
/// The most points a page side shows at: the PDF format's own limit of
/// 200 inches, a hundred times over for a large `/UserUnit`.
const MAX_SIDE_PT: f32 = 1_440_000.;

/// A page side as the pane lays it out: at least a point and at most
/// `MAX_SIDE_PT`, so a malformed box of zero, infinite, or NaN height
/// never turns the layout's sums and the scroll into NaN.
pub fn page_side(side: f32) -> f32 {
    if side.is_finite() {
        side.abs().clamp(1., MAX_SIDE_PT)
    } else {
        1.
    }
}

pub fn render_size(width: u32, aspect: f32) -> (u32, u32) {
    let aspect = if aspect.is_finite() && aspect > 0. {
        f64::from(aspect)
    } else {
        1.
    };
    let max = f64::from(MAX_SIDE);
    let mut w = f64::from(width.max(1)).min(max);
    w = w.min(max / aspect);
    w = w.min((MAX_PAGE_PIXELS as f64 / aspect).sqrt());
    let w = (w.floor() as u32).clamp(1, MAX_SIDE);
    let h = ((f64::from(w) * aspect).round() as u32).clamp(1, MAX_SIDE);
    (w, h)
}

fn render(doc: &PdfDocument<'static>, (page, width): Want) -> Result<Rendered, String> {
    let started = Instant::now();
    let page = doc.pages().get(page as i32).map_err(|e| format!("{e:?}"))?;
    let aspect = page.height().value.abs() / page.width().value.abs().max(1.);
    let (width, height) = render_size(width, aspect);
    // The exact size, so a page far thinner than a pixel still gets one
    // row rather than a bitmap PDFium refuses to make.
    let config = PdfRenderConfig::new()
        .set_fixed_size(width as Pixels, height as Pixels)
        .render_form_data(true)
        .render_annotations(true)
        // Blue first, as GPUI's images take them; the crate's default is
        // red first.
        .set_reverse_byte_order(false)
        .set_clear_color(PdfColor::WHITE);
    let bitmap = page
        .render_with_config(&config)
        .map_err(|e| format!("{e:?}"))?;
    let (w, h) = (bitmap.width().max(1) as u32, bitmap.height().max(1) as u32);
    let raw = bitmap.as_raw_bytes();
    let stride = raw.len() / h as usize;
    let row = w as usize * 4;
    if stride < row {
        return Err(format!("a bitmap of {} bytes for {w}x{h}", raw.len()));
    }
    let mut bgra = Vec::with_capacity(row * h as usize);
    for y in 0..h as usize {
        bgra.extend_from_slice(&raw[y * stride..y * stride + row]);
    }
    // A page is opaque paper, whatever its alpha says.
    for pixel in bgra.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Ok(Rendered {
        width: w,
        height: h,
        bgra,
        took: started.elapsed(),
    })
}

fn page_chars(doc: &PdfDocument<'static>, index: u32) -> Result<Vec<TextChar>, String> {
    let page = doc
        .pages()
        .get(index as i32)
        .map_err(|e| format!("{e:?}"))?;
    let frame = annots::frame_of(&page);
    let text = page.text().map_err(|e| format!("{e:?}"))?;
    let mut chars = vec![];
    for ch in text.chars().iter() {
        let Some(c) = ch.unicode_char() else {
            continue;
        };
        let rect = ch
            .loose_bounds()
            .map(|r| {
                frame.rect_to_shown([
                    r.left().value,
                    r.bottom().value,
                    r.right().value,
                    r.top().value,
                ])
            })
            .unwrap_or([0.; 4]);
        chars.push(TextChar { c, rect });
    }
    Ok(chars)
}

fn all_text(doc: &PdfDocument<'static>) -> Result<Vec<String>, String> {
    let mut pages = vec![];
    for page in doc.pages().iter() {
        let text = page.text().map(|text| text.all()).unwrap_or_default();
        pages.push(text.replace('\0', ""));
    }
    Ok(pages)
}

/// Whether a file starts the way a PDF does, which the drop and Open with
/// check before anything reads the rest.
pub fn looks_like_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}
