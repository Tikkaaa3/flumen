//! Annotations in the PDF file, on the PDFium thread: finding the ones
//! Flumen wrote, taking them and the other apps' deleted ones out of a copy
//! to show, and writing every mark into a new copy of the file as a
//! standard annotation with its own appearance stream, so other viewers
//! show it as Flumen drew it.
//!
//! Places come in as the page shows, in points from its top-left corner
//! with its rotation applied, and `PageFrame` turns them into the page's
//! own PDF units, which an annotation's rect and appearance use.

use std::collections::{BTreeSet, HashMap};
use std::os::raw::{c_int, c_ulong, c_void};

use flumen_model::{foreign_key, foreign_key_nth};
use pdfium_render::prelude::*;

/// The key in an annotation's dictionary that marks it as Flumen's, and
/// holds what Flumen needs to open it again for editing. Flumen's own `/NM`
/// starts with `focus-`, but only this key makes an annotation Flumen's:
/// another app may keep the name on an annotation it rewrote.
///
/// The key, the `/NM` prefix, and the `focus1` payload start are the file
/// format the app wrote as Focus, kept as they were so the marks in every
/// PDF saved before the rename open again as the app's own.
pub const MARK_KEY: &str = "FocusMark";

/// PDF annotation subtypes, as PDFium numbers them.
pub mod subtype {
    pub const SQUARE: i32 = 5;
    pub const CIRCLE: i32 = 6;
    pub const HIGHLIGHT: i32 = 9;
    pub const UNDERLINE: i32 = 10;
    pub const STRIKEOUT: i32 = 12;
    pub const STAMP: i32 = 13;
    pub const INK: i32 = 15;
    pub const POPUP: i32 = 16;
}

const COLOR_STROKE: u32 = 0;
const COLOR_INTERIOR: u32 = 1;
const FLAG_PRINT: c_int = 4;
const AP_NORMAL: u32 = 0;
const NO_INCREMENTAL: std::ffi::c_ulong = 2;
/// `FPDF_FONT_TRUETYPE`, for a font loaded from a file's bytes.
const FONT_TRUETYPE: c_int = 2;

/// Where a page's own PDF units sit as it shows: its visible box (the
/// crop box within the media box), and its turn in quarter turns
/// clockwise.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PageFrame {
    /// Left, bottom, right, top, in PDF units.
    pub bbox: [f32; 4],
    /// 0 to 3 quarter turns clockwise, as `/Rotate` says.
    pub turns: u8,
}

impl PageFrame {
    /// The page's size as it shows, in points.
    #[cfg(test)]
    pub fn shown_size(self) -> [f32; 2] {
        let [x0, y0, x1, y1] = self.bbox;
        let (w, h) = (x1 - x0, y1 - y0);
        if self.turns % 2 == 1 { [h, w] } else { [w, h] }
    }

    /// A place as the page shows, from its top-left corner, in its own
    /// PDF units.
    pub fn to_pdf(self, [dx, dy]: [f32; 2]) -> [f32; 2] {
        let [x0, y0, x1, y1] = self.bbox;
        match self.turns % 4 {
            0 => [x0 + dx, y1 - dy],
            1 => [x0 + dy, y0 + dx],
            2 => [x1 - dx, y0 + dy],
            _ => [x1 - dy, y1 - dx],
        }
    }

    /// The other way: a place in PDF units as the page shows it.
    pub fn to_shown(self, [ux, uy]: [f32; 2]) -> [f32; 2] {
        let [x0, y0, x1, y1] = self.bbox;
        match self.turns % 4 {
            0 => [ux - x0, y1 - uy],
            1 => [uy - y0, ux - x0],
            2 => [x1 - ux, uy - y0],
            _ => [y1 - uy, x1 - ux],
        }
    }

    /// A box as the page shows, left, top, right, bottom, as a rect in PDF
    /// units: left, bottom, right, top.
    pub fn rect_to_pdf(self, [l, t, r, b]: [f32; 4]) -> [f32; 4] {
        let a = self.to_pdf([l, t]);
        let c = self.to_pdf([r, b]);
        [
            a[0].min(c[0]),
            a[1].min(c[1]),
            a[0].max(c[0]),
            a[1].max(c[1]),
        ]
    }

    /// A rect in PDF units as a box the page shows.
    pub fn rect_to_shown(self, [l, b, r, t]: [f32; 4]) -> [f32; 4] {
        let a = self.to_shown([l, b]);
        let c = self.to_shown([r, t]);
        [
            a[0].min(c[0]),
            a[1].min(c[1]),
            a[0].max(c[0]),
            a[1].max(c[1]),
        ]
    }

    /// The turn text written upright on the shown page takes in PDF units,
    /// as a matrix's a, b, c, d.
    fn text_turn(self) -> [f64; 4] {
        match self.turns % 4 {
            0 => [1., 0., 0., 1.],
            1 => [0., 1., -1., 0.],
            2 => [-1., 0., 0., -1.],
            _ => [0., -1., 1., 0.],
        }
    }
}

/// One thing an annotation's appearance paints, in points on the page as
/// it shows.
#[derive(Clone, PartialEq, Debug)]
pub enum Paint {
    Line {
        points: Vec<[f32; 2]>,
        width: f32,
        color: [u8; 3],
    },
    Fill {
        ring: Vec<[f32; 2]>,
        color: [u8; 3],
    },
}

/// What kind of standard annotation a mark is written as.
#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    /// A pen or highlighter stroke, with its points for `/InkList`.
    Ink(Vec<[f32; 2]>),
    Square,
    Circle,
    Polygon,
    /// A line or an arrow, along what it paints.
    PolyLine,
    /// A typed note: its lines from the top, the size of its text, and the
    /// top-left of its first line.
    Note {
        lines: Vec<String>,
        size: f32,
        at: [f32; 2],
    },
    /// Text markup over these lines' boxes, left, top, right, bottom.
    Highlight(Vec<[f32; 4]>),
    Underline(Vec<[f32; 4]>),
    Strike(Vec<[f32; 4]>),
}

/// A mark to write into the file.
#[derive(Clone, PartialEq, Debug)]
pub struct Annot {
    pub page: u32,
    pub kind: Kind,
    /// Its colour, for viewers that read `/C`.
    pub color: [u8; 3],
    /// From 0 to 1, as `/CA`.
    pub opacity: f32,
    pub paints: Vec<Paint>,
    /// `/Contents`: the text a viewer's comment list shows.
    pub contents: String,
    /// What Flumen reads back, in `MARK_KEY`.
    pub payload: String,
    /// `/NM`.
    pub name: String,
}

impl Annot {
    /// Its box on the shown page, left, top, right, bottom: what it paints,
    /// with room for its line widths.
    pub fn shown_rect(&self) -> Option<[f32; 4]> {
        let mut rect: Option<[f32; 4]> = None;
        let mut grow = |[x, y]: [f32; 2], pad: f32| {
            let r = rect.get_or_insert([x - pad, y - pad, x + pad, y + pad]);
            r[0] = r[0].min(x - pad);
            r[1] = r[1].min(y - pad);
            r[2] = r[2].max(x + pad);
            r[3] = r[3].max(y + pad);
        };
        for paint in &self.paints {
            match paint {
                Paint::Line { points, width, .. } => {
                    for p in points {
                        grow(*p, width / 2. + 1.);
                    }
                }
                Paint::Fill { ring, .. } => {
                    for p in ring {
                        grow(*p, 1.);
                    }
                }
            }
        }
        match &self.kind {
            Kind::Highlight(rects) | Kind::Underline(rects) | Kind::Strike(rects) => {
                for r in rects {
                    grow([r[0], r[1]], 0.);
                    grow([r[2], r[3]], 0.);
                }
            }
            Kind::Note { lines, size, at } => {
                let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1);
                let w = (longest as f32 * size * 0.6).max(*size);
                let h = lines.len().max(1) as f32 * size * 1.25;
                grow(*at, 1.);
                grow([at[0] + w, at[1] + h], 1.);
            }
            _ => {}
        }
        rect.filter(|r| r.iter().all(|v| v.is_finite()))
    }
}

/// An annotation of another app's on a page, as the view lists it.
#[derive(Clone, PartialEq, Debug)]
pub struct Foreign {
    pub key: String,
    pub subtype: i32,
    /// On the shown page, left, top, right, bottom.
    pub rect: [f32; 4],
}

/// What reading a file's annotations found.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Scanned {
    /// Each of Flumen's own annotations: its page and its payload.
    pub flumen: Vec<(u32, String)>,
    /// The bytes to show: the file without Flumen's annotations and without
    /// the other apps' ones in `dropped`. `None` when nothing was taken out.
    pub shown: Option<Vec<u8>>,
}

/// What a payload Flumen wrote starts with.
const PAYLOAD_START: &str = "focus1\t";
/// The most one payload may take, in PDFium's UTF-16 bytes: a megabyte of
/// text. A bigger one isn't Flumen's, which never writes one near it.
const PAYLOAD_MAX: usize = 2 << 20;
/// The most every payload of one file may take together, read or not, and
/// the most annotations whose payload is read, so a small file that names
/// one big string from many annotations can't make Flumen copy it each time.
const PAYLOADS_MAX: usize = 64 << 20;
const READS_MAX: usize = 100_000;

/// What reading one file's payloads may still take. A scan and a write of
/// the same bytes spend it in the same order, so they find the same
/// annotations Flumen's.
struct Budget {
    bytes: usize,
    reads: usize,
}

impl Budget {
    fn new() -> Budget {
        Budget {
            bytes: PAYLOADS_MAX,
            reads: READS_MAX,
        }
    }
}

/// Whether a file may hold an annotation Flumen wrote, from its bytes: it
/// names the key, spelled plainly or with `#` escapes, or it keeps objects
/// in compressed object streams, where no key shows. True whenever PDFium
/// could find the key, so the scan never misses one a write would find.
pub fn may_hold_marks(bytes: &[u8]) -> bool {
    let mut at = 0;
    while let Some(slash) = bytes[at..].iter().position(|&b| b == b'/') {
        let start = at + slash + 1;
        let mut end = start;
        while end < bytes.len() && !is_delimiter(bytes[end]) {
            end += 1;
        }
        let name = decode_name(&bytes[start..end]);
        if name == MARK_KEY.as_bytes() || name == b"ObjStm" {
            return true;
        }
        at = end.max(start);
    }
    false
}

fn is_delimiter(b: u8) -> bool {
    b.is_ascii_whitespace() || b == 0 || b"()<>[]{}/%".contains(&b)
}

/// A PDF name's bytes with each `#xx` escape read.
fn decode_name(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if raw[i] == b'#'
            && i + 2 < raw.len()
            && let (Some(h), Some(l)) = (hex(raw[i + 1]), hex(raw[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

/// A document PDFium opened from bytes that live as long as it does.
struct RawDoc<'a> {
    pdfium: &'a Pdfium,
    doc: FPDF_DOCUMENT,
    // The bytes the document reads, kept until it closes.
    _bytes: &'a [u8],
    /// The fonts typed notes were written with, by file (empty for
    /// Helvetica), loaded once per document so each is in the file once.
    fonts: std::cell::RefCell<HashMap<&'static str, FPDF_FONT>>,
}

/// Windows fonts a typed note may be written with when Helvetica can't
/// spell it, tried in order: each is one TrueType face, which PDFium can
/// embed. Between them they cover Latin, Greek, Cyrillic, Hebrew, Arabic,
/// Thai, Indic scripts, Korean, and symbols.
const NOTE_FONTS: [&str; 7] = [
    "segoeui.ttf",
    "arial.ttf",
    "tahoma.ttf",
    "malgun.ttf",
    "ebrima.ttf",
    "gadugi.ttf",
    "seguisym.ttf",
];

/// Whether Helvetica, as a standard font in WinAnsi, can spell `text`:
/// Latin-1's printable characters and the few WinAnsi adds.
fn helvetica_spells(text: &str) -> bool {
    text.chars().all(|c| {
        matches!(u32::from(c), 0x20..=0x7e | 0xa0..=0xff)
            || "\u{20ac}\u{201a}\u{192}\u{201e}\u{2026}\u{2020}\u{2021}\u{2c6}\u{2030}\u{160}\u{2039}\u{152}\u{17d}\u{2018}\u{2019}\u{201c}\u{201d}\u{2022}\u{2013}\u{2014}\u{2dc}\u{2122}\u{161}\u{203a}\u{153}\u{17e}\u{178}\t"
                .contains(c)
    })
}

/// Whether the font in `data` has a glyph for every character of `text`
/// but spaces.
fn font_spells(data: &[u8], text: &str) -> bool {
    ttf_parser::Face::parse(data, 0).is_ok_and(|face| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .all(|c| face.glyph_index(c).is_some_and(|glyph| glyph.0 != 0))
    })
}

impl<'a> RawDoc<'a> {
    fn open(pdfium: &'a Pdfium, bytes: &'a [u8]) -> Result<RawDoc<'a>, String> {
        let doc = unsafe { pdfium.bindings().FPDF_LoadMemDocument64(bytes, None) };
        if doc.is_null() {
            return Err(format!("PDFium can't open the file (error {})", unsafe {
                pdfium.bindings().FPDF_GetLastError()
            }));
        }
        Ok(RawDoc {
            pdfium,
            doc,
            _bytes: bytes,
            fonts: Default::default(),
        })
    }

    fn b(&self) -> &dyn PdfiumLibraryBindings {
        self.pdfium.bindings()
    }

    /// The font a typed note's `lines` are written with: Helvetica when it
    /// spells them, else the first of `NOTE_FONTS` that does, and
    /// Helvetica again when none does (the note's `/Contents` still holds
    /// its text).
    fn note_font(&self, lines: &[String]) -> Result<FPDF_FONT, String> {
        let text = lines.concat();
        let fonts_dir = std::env::var_os("WINDIR")
            .map(|dir| std::path::PathBuf::from(dir).join("Fonts"))
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows\Fonts"));
        let file = if helvetica_spells(&text) {
            None
        } else {
            NOTE_FONTS.into_iter().find_map(|name| {
                let data = std::fs::read(fonts_dir.join(name)).ok()?;
                font_spells(&data, &text).then_some((name, data))
            })
        };
        let key = file.as_ref().map_or("", |(name, _)| *name);
        if let Some(&font) = self.fonts.borrow().get(key) {
            return Ok(font);
        }
        let b = self.b();
        let font = match &file {
            Some((_, data)) => unsafe {
                b.FPDFText_LoadFont(self.doc, data.as_ptr(), data.len() as _, FONT_TRUETYPE, 1)
            },
            None => std::ptr::null_mut(),
        };
        let font = if font.is_null() {
            unsafe { b.FPDFText_LoadStandardFont(self.doc, "Helvetica") }
        } else {
            font
        };
        if font.is_null() {
            return Err("PDFium has no font for a typed note".into());
        }
        self.fonts.borrow_mut().insert(key, font);
        Ok(font)
    }

    fn pages(&self) -> i32 {
        unsafe { self.b().FPDF_GetPageCount(self.doc) }
    }

    fn page(&self, index: i32) -> Result<RawPage<'_, 'a>, String> {
        let page = unsafe { self.b().FPDF_LoadPage(self.doc, index) };
        if page.is_null() {
            return Err(format!("page {} won't load", index + 1));
        }
        Ok(RawPage { doc: self, page })
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        #[repr(C)]
        struct Sink {
            write: FPDF_FILEWRITE,
            out: Vec<u8>,
        }
        unsafe extern "C" fn write_block(
            this: *mut FPDF_FILEWRITE,
            data: *const c_void,
            size: c_ulong,
        ) -> c_int {
            // `write` is the first field of a `#[repr(C)]` `Sink`.
            let sink = unsafe { &mut *(this as *mut Sink) };
            let data = unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) };
            sink.out.extend_from_slice(data);
            1
        }
        let mut sink = Sink {
            write: FPDF_FILEWRITE {
                version: 1,
                WriteBlock: Some(write_block),
            },
            out: vec![],
        };
        let saved = unsafe {
            self.b()
                .FPDF_SaveAsCopy(self.doc, &mut sink.write, NO_INCREMENTAL)
        };
        if saved == 0 || sink.out.is_empty() {
            return Err("PDFium couldn't write the file".into());
        }
        Ok(sink.out)
    }
}

impl Drop for RawDoc<'_> {
    fn drop(&mut self) {
        for (_, font) in self.fonts.borrow_mut().drain() {
            unsafe { self.b().FPDFFont_Close(font) };
        }
        unsafe { self.b().FPDF_CloseDocument(self.doc) };
    }
}

struct RawPage<'d, 'a> {
    doc: &'d RawDoc<'a>,
    page: FPDF_PAGE,
}

impl RawPage<'_, '_> {
    fn b(&self) -> &dyn PdfiumLibraryBindings {
        self.doc.b()
    }

    fn frame(&self) -> PageFrame {
        let mut rect = FS_RECTF {
            left: 0.,
            top: 0.,
            right: 0.,
            bottom: 0.,
        };
        unsafe { self.b().FPDF_GetPageBoundingBox(self.page, &mut rect) };
        let (l, r) = (rect.left.min(rect.right), rect.left.max(rect.right));
        let (b, t) = (rect.bottom.min(rect.top), rect.bottom.max(rect.top));
        let turns = unsafe { self.b().FPDFPage_GetRotation(self.page) }.rem_euclid(4) as u8;
        PageFrame {
            bbox: [l, b, r, t],
            turns,
        }
    }

    fn annot_count(&self) -> i32 {
        unsafe { self.b().FPDFPage_GetAnnotCount(self.page) }
    }

    /// Calls `f` with annotation `index`, then closes it.
    fn with_annot<T>(&self, index: i32, f: impl FnOnce(FPDF_ANNOTATION) -> T) -> Option<T> {
        let annot = unsafe { self.b().FPDFPage_GetAnnot(self.page, index) };
        if annot.is_null() {
            return None;
        }
        let out = f(annot);
        unsafe { self.b().FPDFPage_CloseAnnot(annot) };
        Some(out)
    }

    /// The annotation's payload, when it is one Flumen wrote, within what
    /// `budget` still allows.
    fn payload(&self, annot: FPDF_ANNOTATION, budget: &mut Budget) -> Option<String> {
        let b = self.b();
        let len = unsafe { b.FPDFAnnot_GetStringValue(annot, MARK_KEY, std::ptr::null_mut(), 0) }
            as usize;
        if len <= 2 || len > PAYLOAD_MAX || len > budget.bytes || budget.reads == 0 {
            return None;
        }
        budget.bytes -= len;
        budget.reads -= 1;
        self.string(annot, MARK_KEY)
            .filter(|payload| payload.starts_with(PAYLOAD_START))
    }

    fn string(&self, annot: FPDF_ANNOTATION, key: &str) -> Option<String> {
        let b = self.b();
        let len = unsafe { b.FPDFAnnot_GetStringValue(annot, key, std::ptr::null_mut(), 0) };
        if len <= 2 {
            return None;
        }
        let mut buffer: Vec<u16> = vec![0; (len as usize).div_ceil(2)];
        unsafe {
            b.FPDFAnnot_GetStringValue(annot, key, buffer.as_mut_ptr(), len);
        }
        while buffer.last() == Some(&0) {
            buffer.pop();
        }
        Some(String::from_utf16_lossy(&buffer))
    }

    fn subtype(&self, annot: FPDF_ANNOTATION) -> i32 {
        unsafe { self.b().FPDFAnnot_GetSubtype(annot) }
    }

    fn rect(&self, annot: FPDF_ANNOTATION) -> [f32; 4] {
        let mut rect = FS_RECTF {
            left: 0.,
            top: 0.,
            right: 0.,
            bottom: 0.,
        };
        unsafe { self.b().FPDFAnnot_GetRect(annot, &mut rect) };
        [
            rect.left.min(rect.right),
            rect.bottom.min(rect.top),
            rect.left.max(rect.right),
            rect.bottom.max(rect.top),
        ]
    }

    /// Takes out Flumen's annotations and the dropped ones of other apps,
    /// returning each of Flumen's payloads, and whether anything went. An
    /// annotation is Flumen's only when it holds a payload Flumen wrote,
    /// within `budget`, so what a scan adopts and what a write takes out are
    /// always the same ones. With `keep`, Flumen's are left in as the file's
    /// own, which a note that couldn't take them needs, and `clear` empties
    /// their payloads, so later they read as the file's own too.
    fn take_out(
        &self,
        page: u32,
        dropped: &BTreeSet<String>,
        budget: &mut Budget,
        keep: bool,
        clear: bool,
    ) -> Result<(Vec<String>, bool), String> {
        let mut payloads = vec![];
        let mut gone = vec![];
        let mut kept = vec![];
        let mut nth: HashMap<String, u32> = HashMap::new();
        for index in 0..self.annot_count() {
            let seen = self.with_annot(index, |annot| {
                let payload = self.payload(annot, budget);
                let rect = self.rect(annot);
                (payload, self.subtype(annot), rect)
            });
            let Some((payload, sub, rect)) = seen else {
                continue;
            };
            if let Some(payload) = payload.filter(|_| !keep) {
                payloads.push(payload);
                gone.push(index);
                continue;
            }
            if keep {
                kept.push(index);
            }
            let base = foreign_key(page, sub, rect);
            let n = nth.entry(base).or_default();
            let key = foreign_key_nth(page, sub, rect, *n);
            *n += 1;
            if dropped.contains(&key) {
                gone.push(index);
            }
        }
        if clear {
            for &index in kept.iter().filter(|i| !gone.contains(i)) {
                self.with_annot(index, |annot| {
                    let has = self.string(annot, MARK_KEY).is_some();
                    if has
                        && unsafe { self.b().FPDFAnnot_SetStringValue_str(annot, MARK_KEY, "") }
                            == 0
                    {
                        return Err("PDFium couldn't keep an annotation as the file's own");
                    }
                    Ok(())
                })
                .transpose()?;
            }
        }
        let any = !gone.is_empty();
        for index in gone.into_iter().rev() {
            unsafe { self.b().FPDFPage_RemoveAnnot(self.page, index) };
        }
        Ok((payloads, any))
    }

    fn add(&self, annot: &Annot) -> Result<(), String> {
        let frame = self.frame();
        let b = self.b();
        let sub = match &annot.kind {
            // PDFium makes no line, polygon, or polyline annotation, so those
            // are ink, which every viewer shows from its appearance.
            Kind::Ink(_) | Kind::Polygon | Kind::PolyLine => subtype::INK,
            Kind::Square => subtype::SQUARE,
            Kind::Circle => subtype::CIRCLE,
            Kind::Note { .. } => subtype::STAMP,
            Kind::Highlight(_) => subtype::HIGHLIGHT,
            Kind::Underline(_) => subtype::UNDERLINE,
            Kind::Strike(_) => subtype::STRIKEOUT,
        };
        let Some(shown) = annot.shown_rect() else {
            return Ok(());
        };
        let rect = frame.rect_to_pdf(shown);
        let handle = unsafe { b.FPDFPage_CreateAnnot(self.page, sub as _) };
        if handle.is_null() {
            return Err("PDFium refused an annotation".into());
        }
        let done = (|| {
            let fs = FS_RECTF {
                left: rect[0],
                bottom: rect[1],
                right: rect[2],
                top: rect[3],
            };
            unsafe {
                b.FPDFAnnot_SetRect(handle, &fs);
                b.FPDFAnnot_SetFlags(handle, FLAG_PRINT);
            }
            let [r, g, bl] = annot.color.map(u32::from);
            let alpha = (annot.opacity.clamp(0., 1.) * 255.).round() as u32;
            unsafe {
                b.FPDFAnnot_SetColor(handle, COLOR_STROKE as _, r, g, bl, alpha);
            }
            if let Some(Paint::Fill { color, .. }) = annot
                .paints
                .iter()
                .find(|p| matches!(p, Paint::Fill { .. }))
                .filter(|_| matches!(annot.kind, Kind::Square | Kind::Circle | Kind::Polygon))
            {
                let [r, g, bl] = color.map(u32::from);
                unsafe { b.FPDFAnnot_SetColor(handle, COLOR_INTERIOR as _, r, g, bl, alpha) };
            }
            match &annot.kind {
                Kind::Ink(_) | Kind::Polygon | Kind::PolyLine => {
                    let lines: Vec<&Vec<[f32; 2]>> = match &annot.kind {
                        Kind::Ink(points) => vec![points],
                        _ => annot
                            .paints
                            .iter()
                            .filter_map(|p| match p {
                                Paint::Line { points, .. } => Some(points),
                                Paint::Fill { .. } => None,
                            })
                            .collect(),
                    };
                    for line in lines {
                        let points: Vec<FS_POINTF> = line
                            .iter()
                            .map(|p| {
                                let [x, y] = frame.to_pdf(*p);
                                FS_POINTF { x, y }
                            })
                            .collect();
                        if !points.is_empty() {
                            unsafe {
                                b.FPDFAnnot_AddInkStroke(handle, points.as_ptr(), points.len())
                            };
                        }
                    }
                }
                Kind::Highlight(rects) | Kind::Underline(rects) | Kind::Strike(rects) => {
                    for r in rects {
                        // Top-left, top-right, bottom-left, bottom-right, as
                        // viewers read QuadPoints.
                        let tl = frame.to_pdf([r[0], r[1]]);
                        let tr = frame.to_pdf([r[2], r[1]]);
                        let bl = frame.to_pdf([r[0], r[3]]);
                        let br = frame.to_pdf([r[2], r[3]]);
                        let quad = FS_QUADPOINTSF {
                            x1: tl[0],
                            y1: tl[1],
                            x2: tr[0],
                            y2: tr[1],
                            x3: bl[0],
                            y3: bl[1],
                            x4: br[0],
                            y4: br[1],
                        };
                        unsafe { b.FPDFAnnot_AppendAttachmentPoints(handle, &quad) };
                    }
                }
                _ => {}
            }
            let ok = unsafe {
                b.FPDFAnnot_SetStringValue_str(handle, MARK_KEY, &annot.payload) != 0
                    && b.FPDFAnnot_SetStringValue_str(handle, "NM", &annot.name) != 0
                    && b.FPDFAnnot_SetStringValue_str(handle, "Contents", &annot.contents) != 0
                    && b.FPDFAnnot_SetStringValue_str(handle, "T", "Flumen") != 0
            };
            if !ok {
                return Err("PDFium couldn't name an annotation".into());
            }
            match &annot.kind {
                Kind::Note { lines, size, at } => {
                    self.write_note(handle, &frame, lines, *size, *at, annot.color)
                }
                _ => {
                    let stream = appearance(
                        &annot.paints,
                        &frame,
                        &annot.kind,
                        annot.opacity,
                        annot.color,
                    );
                    let set = unsafe { b.FPDFAnnot_SetAP_str(handle, AP_NORMAL as _, &stream) };
                    if set == 0 {
                        return Err("PDFium refused an appearance".into());
                    }
                    Ok(())
                }
            }
        })();
        unsafe { b.FPDFPage_CloseAnnot(handle) };
        done
    }

    /// A typed note's appearance: its lines as text objects in the stamp's
    /// appearance, which PDFium writes with their font. Text Helvetica can
    /// spell uses it, which adds nothing to the file; other text uses the
    /// first Windows font that has every character, embedded, so other
    /// apps draw it too.
    fn write_note(
        &self,
        handle: FPDF_ANNOTATION,
        frame: &PageFrame,
        lines: &[String],
        size: f32,
        at: [f32; 2],
        color: [u8; 3],
    ) -> Result<(), String> {
        let b = self.b();
        let font = self.doc.note_font(lines)?;
        let [a, bb, c, d] = frame.text_turn();
        for (n, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let obj = unsafe { b.FPDFPageObj_CreateTextObj(self.doc.doc, font, size) };
            if obj.is_null() {
                return Err("PDFium couldn't make text".into());
            }
            let wide: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
            let baseline = [at[0], at[1] + size * (1.25 * n as f32 + 0.95)];
            let [x, y] = frame.to_pdf(baseline);
            let [r, g, bl] = color.map(u32::from);
            unsafe {
                b.FPDFText_SetText(obj, wide.as_ptr());
                b.FPDFPageObj_SetFillColor(obj, r, g, bl, 255);
                b.FPDFPageObj_Transform(obj, a, bb, c, d, f64::from(x), f64::from(y));
                if b.FPDFAnnot_AppendObject(handle, obj) == 0 {
                    b.FPDFPageObj_Destroy(obj);
                    return Err("PDFium refused a note's text".into());
                }
            }
        }
        Ok(())
    }
}

impl Drop for RawPage<'_, '_> {
    fn drop(&mut self) {
        unsafe { self.b().FPDF_ClosePage(self.page) };
    }
}

/// A content stream that paints `paints`, in PDF units. Its opacity comes
/// from the annotation's `/CA`, which PDFium turns into the stream's
/// graphics state.
fn appearance(
    paints: &[Paint],
    frame: &PageFrame,
    kind: &Kind,
    opacity: f32,
    color: [u8; 3],
) -> String {
    let mut s = String::from("q\n");
    // PDFium gives the stream this graphics state, with `/CA`, only for an
    // annotation that is see-through.
    if (opacity.clamp(0., 1.) * 255.).round() < 255. {
        s.push_str("/GS gs\n");
    }
    let pt = |p: [f32; 2]| {
        let [x, y] = frame.to_pdf(p);
        format!("{x:.2} {y:.2}")
    };
    let rgb = |c: [u8; 3]| c.map(|v| format!("{:.3}", f32::from(v) / 255.)).join(" ");
    for paint in paints {
        match paint {
            Paint::Line {
                points,
                width,
                color,
            } => {
                let Some(first) = points.first() else {
                    continue;
                };
                s.push_str(&format!("{} RG {width:.2} w 1 J 1 j\n", rgb(*color)));
                s.push_str(&format!("{} m\n", pt(*first)));
                if points.len() == 1 {
                    s.push_str(&format!("{} l\n", pt([first[0] + 0.01, first[1]])));
                }
                for p in &points[1..] {
                    s.push_str(&format!("{} l\n", pt(*p)));
                }
                s.push_str("S\n");
            }
            Paint::Fill { ring, color } => {
                let Some(first) = ring.first() else {
                    continue;
                };
                s.push_str(&format!("{} rg\n{} m\n", rgb(*color), pt(*first)));
                for p in &ring[1..] {
                    s.push_str(&format!("{} l\n", pt(*p)));
                }
                s.push_str("h f\n");
            }
        }
    }
    // Text markup draws from its boxes.
    let markup = |rects: &[[f32; 4]], f: &dyn Fn([f32; 4]) -> Vec<[f32; 2]>, fill: bool| {
        let mut out = String::new();
        for r in rects {
            let ring = f(*r);
            out.push_str(&format!("{} m\n", pt(ring[0])));
            for p in &ring[1..] {
                out.push_str(&format!("{} l\n", pt(*p)));
            }
            out.push_str(if fill { "h f\n" } else { "S\n" });
        }
        out
    };
    if matches!(
        kind,
        Kind::Highlight(_) | Kind::Underline(_) | Kind::Strike(_)
    ) {
        s.push_str(&format!(
            "{0} rg {0} RG
",
            rgb(color)
        ));
    }
    match kind {
        Kind::Highlight(rects) => {
            s.push_str(&markup(
                rects,
                &|r| vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]],
                true,
            ));
        }
        Kind::Underline(rects) => {
            let h = rects.first().map_or(1., |r| ((r[3] - r[1]) / 14.).max(0.6));
            s.push_str(&format!("{h:.2} w\n"));
            s.push_str(&markup(
                rects,
                &|r| {
                    let y = r[3] - h;
                    vec![[r[0], y], [r[2], y]]
                },
                false,
            ));
        }
        Kind::Strike(rects) => {
            let h = rects.first().map_or(1., |r| ((r[3] - r[1]) / 14.).max(0.6));
            s.push_str(&format!("{h:.2} w\n"));
            s.push_str(&markup(
                rects,
                &|r| {
                    let y = (r[1] + r[3]) / 2.;
                    vec![[r[0], y], [r[2], y]]
                },
                false,
            ));
        }
        _ => {}
    }
    s.push_str("Q\n");
    s
}

/// Reads the file's annotations: Flumen's own, and with them taken out,
/// and the other apps' `dropped` ones, the bytes to show. With `keep`,
/// Flumen's stay in and show as the file's own, and none is returned.
pub fn scan(
    pdfium: &Pdfium,
    bytes: &[u8],
    dropped: &BTreeSet<String>,
    keep: bool,
) -> Result<Scanned, String> {
    if !may_hold_marks(bytes) && dropped.is_empty() {
        return Ok(Scanned::default());
    }
    let doc = RawDoc::open(pdfium, bytes)?;
    let mut scanned = Scanned::default();
    let mut changed = false;
    let mut budget = Budget::new();
    for index in 0..doc.pages() {
        let page = doc.page(index)?;
        let (payloads, any) = page.take_out(index as u32, dropped, &mut budget, keep, false)?;
        scanned
            .flumen
            .extend(payloads.into_iter().map(|p| (index as u32, p)));
        changed |= any;
    }
    if changed {
        scanned.shown = Some(doc.save()?);
    }
    Ok(scanned)
}

/// A new copy of the file with every mark of `annots` written in, after
/// taking out what Flumen wrote before and the other apps' `dropped` ones.
/// With `keep`, what Flumen wrote before stays, as the file's own from now
/// on: for a note that couldn't take it, so it is never lost.
pub fn write(
    pdfium: &Pdfium,
    bytes: &[u8],
    annots: &[Annot],
    dropped: &BTreeSet<String>,
    keep: bool,
) -> Result<Vec<u8>, String> {
    let doc = RawDoc::open(pdfium, bytes)?;
    let count = doc.pages();
    let mut budget = Budget::new();
    for index in 0..count {
        let page = doc.page(index)?;
        page.take_out(index as u32, dropped, &mut budget, keep, keep)?;
        for annot in annots.iter().filter(|a| a.page as i32 == index) {
            page.add(annot)?;
        }
    }
    if let Some(annot) = annots.iter().find(|a| a.page as i32 >= count) {
        return Err(format!("page {} is past the file's end", annot.page + 1));
    }
    doc.save()
}

/// Each annotation of another app on a page of a document PDFium has open,
/// with the key a delete records it by. The document is the file as it
/// shows, without the `dropped` ones, so each annotation's place among
/// those that share its page, subtype, and rect is counted past them, as
/// the file itself counts it.
pub fn foreign(page: &PdfPage, index: u32, dropped: &BTreeSet<String>) -> Vec<Foreign> {
    let frame = frame_of(page);
    let mut nth: HashMap<String, u32> = HashMap::new();
    let mut out = vec![];
    for annot in page.annotations().iter() {
        let sub = subtype_of(annot.annotation_type());
        // A popup belongs to its parent, and a link or a form field isn't
        // a mark someone made.
        if matches!(sub, subtype::POPUP | 2 | 20) {
            continue;
        }
        let Ok(bounds) = annot.bounds() else { continue };
        let rect = [
            bounds.left().value,
            bounds.bottom().value,
            bounds.right().value,
            bounds.top().value,
        ];
        let rect = [
            rect[0].min(rect[2]),
            rect[1].min(rect[3]),
            rect[0].max(rect[2]),
            rect[1].max(rect[3]),
        ];
        let n = nth.entry(foreign_key(index, sub, rect)).or_default();
        let key = loop {
            let key = foreign_key_nth(index, sub, rect, *n);
            *n += 1;
            if !dropped.contains(&key) {
                break key;
            }
        };
        out.push(Foreign {
            key,
            subtype: sub,
            rect: frame.rect_to_shown(rect),
        });
    }
    out
}

/// A page's frame from pdfium-render's view of it.
pub fn frame_of(page: &PdfPage) -> PageFrame {
    let boundaries = page.boundaries();
    let rect = boundaries
        .crop()
        .or_else(|_| boundaries.media())
        .map(|b| b.bounds);
    let media = boundaries.media().map(|b| b.bounds);
    let bbox = match (rect, media) {
        (Ok(c), Ok(m)) => [
            c.left().value.max(m.left().value),
            c.bottom().value.max(m.bottom().value),
            c.right().value.min(m.right().value),
            c.top().value.min(m.top().value),
        ],
        (Ok(c), _) | (_, Ok(c)) => [
            c.left().value,
            c.bottom().value,
            c.right().value,
            c.top().value,
        ],
        _ => [0., 0., page.width().value, page.height().value],
    };
    let turns = match page.rotation() {
        Ok(PdfPageRenderRotation::Degrees90) => 1,
        Ok(PdfPageRenderRotation::Degrees180) => 2,
        Ok(PdfPageRenderRotation::Degrees270) => 3,
        _ => 0,
    };
    PageFrame { bbox, turns }
}

fn subtype_of(kind: PdfPageAnnotationType) -> i32 {
    use PdfPageAnnotationType as T;
    match kind {
        T::Text => 1,
        T::Link => 2,
        T::FreeText => 3,
        T::Line => 4,
        T::Square => 5,
        T::Circle => 6,
        T::Polygon => 7,
        T::Polyline => 8,
        T::Highlight => 9,
        T::Underline => 10,
        T::Squiggly => 11,
        T::Strikeout => 12,
        T::Stamp => 13,
        T::Caret => 14,
        T::Ink => 15,
        T::Popup => 16,
        T::FileAttachment => 17,
        T::Sound => 18,
        T::Movie => 19,
        T::Widget => 20,
        T::Screen => 21,
        T::PrinterMark => 22,
        T::TrapNet => 23,
        T::Watermark => 24,
        T::ThreeD => 25,
        T::RichMedia => 26,
        T::XfaWidget => 27,
        T::Redacted => 28,
        _ => 0,
    }
}
