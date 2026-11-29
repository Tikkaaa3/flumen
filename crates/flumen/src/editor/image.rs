//! What a frame paints for an image lives here, outside the frame-reuse key,
//! so a finished decode repaints without placing anything again.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ::image::metadata::Orientation;
use ::image::{DynamicImage, Frame as ImageFrame, ImageDecoder, ImageReader, RgbaImage};
use flumen_model::{BlockKind, ImageHash, Rev};
use gpui::{App, Bounds, Context, Global, Pixels, RenderImage, Window};

use super::DocumentEditor;
use super::surface::{Frame, ImagePiece};
use crate::report::{CanvasImageLine, CanvasReport, ImagePieceLine, PageReport, Report};

/// At most this many images paint for the first time in one frame, since
/// the first paint uploads the image: about 5 ms for a 1284-wide copy.
/// The rest paint their placeholder, and the editor asks for the next
/// frame.
pub const UPLOADS_PER_FRAME: usize = 1;
pub const DECODES_IN_FLIGHT: usize = 2;
pub const CACHE_BYTES: usize = 160 << 20;
/// A decoded copy's longest side at a window scale of 1: twice the
/// 642-unit column, so a full-width image stays sharp. It grows with the
/// scale up to `DECODE_MAX_EDGE`, and never passes the file's own size.
const DECODE_EDGE: f32 = 1284.;
const DECODE_MAX_EDGE: u32 = 2048;

/// Where an image file is, from its hash. The store owns the folder, so
/// the editor is given this.
pub type ImagePath = Arc<dyn Fn(ImageHash) -> PathBuf + Send + Sync>;

/// The path function every editor reads files through. Without it every
/// image paints as missing.
pub struct ImageFiles(pub ImagePath);

impl Global for ImageFiles {}

/// Copies a closed editor had on the GPU, which the next editor to paint
/// frees, since only a window can.
#[derive(Default)]
struct Orphans(Vec<Arc<RenderImage>>);

impl Global for Orphans {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failed {
    Missing,
    Undecodable,
}

#[derive(Clone)]
pub enum ImagePaint {
    Ready(Arc<RenderImage>),
    Waiting,
    Failed(Failed),
}

impl ImagePaint {
    pub fn name(&self) -> &'static str {
        match self {
            ImagePaint::Ready(_) => "ready",
            ImagePaint::Waiting => "waiting",
            ImagePaint::Failed(Failed::Missing) => "missing",
            ImagePaint::Failed(Failed::Undecodable) => "undecodable",
        }
    }
}

/// The decoded copies by file, so two blocks showing one file decode it
/// once.
pub(super) struct Images {
    path: Option<ImagePath>,
    entries: HashMap<ImageHash, Entry>,
    /// Frames asked for, the clock `seen` counts in.
    frame: u64,
    held: usize,
    /// The document's rev when the hashes it shows were last checked.
    checked: Option<Rev>,
    drops: Vec<Arc<RenderImage>>,
}

enum Entry {
    /// Decoding to fit `edge`.
    Decoding {
        edge: u32,
    },
    Ready {
        image: Arc<RenderImage>,
        bytes: usize,
        /// Whether a frame painted it, which uploads it to the atlas.
        uploaded: bool,
        seen: u64,
        /// The longest side it was decoded to fit.
        edge: u32,
        /// A sharper copy decoding, to fit this edge, since the image now
        /// shows bigger than `edge`.
        sharper: Option<u32>,
        /// The copy `image` replaced, which paints until `image` uploads.
        previous: Option<Arc<RenderImage>>,
    },
    Failed(Failed),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Wanted {
    pub hash: ImageHash,
    pub in_view: bool,
    /// The longest side its copy needs, in device pixels, from `fit_edge`.
    pub edge: u32,
}

/// The longest side a copy needs to show `shown` device pixels sharp: the
/// next power of two from 256, so a small zoom decodes nothing again, and
/// never past `max_edge`. A view of many small images holds small copies,
/// where each once held one sized for the whole column.
pub(super) fn fit_edge(shown: f32, scale: f32) -> u32 {
    let needed = (shown.max(1.)).ceil() as u32;
    needed
        .max(256)
        .checked_next_power_of_two()
        .unwrap_or(u32::MAX)
        .min(max_edge(scale))
}

#[derive(Default)]
pub(super) struct Asked {
    pub paints: HashMap<ImageHash, ImagePaint>,
    pub decode: Vec<ImageHash>,
    pub uploads: usize,
    /// Set when an image waits for a later frame's upload.
    pub deferred: bool,
}

impl Images {
    pub fn new(path: Option<ImagePath>) -> Images {
        Images {
            path,
            entries: HashMap::new(),
            frame: 0,
            held: 0,
            checked: None,
            drops: vec![],
        }
    }

    pub fn frame(&mut self, wanted: &[Wanted]) -> Asked {
        self.frame += 1;
        let mut asked = Asked::default();
        let mut decoding = self
            .entries
            .values()
            .filter(|entry| {
                matches!(
                    entry,
                    Entry::Decoding { .. }
                        | Entry::Ready {
                            sharper: Some(_),
                            ..
                        }
                )
            })
            .count();
        for want in wanted {
            let paint = match self.entries.get_mut(&want.hash) {
                None => {
                    let ahead = !want.in_view && self.held > CACHE_BYTES;
                    if decoding < DECODES_IN_FLIGHT && !ahead {
                        decoding += 1;
                        self.entries
                            .insert(want.hash, Entry::Decoding { edge: want.edge });
                        asked.decode.push(want.hash);
                    }
                    ImagePaint::Waiting
                }
                Some(Entry::Decoding { .. }) => ImagePaint::Waiting,
                Some(Entry::Failed(failed)) => ImagePaint::Failed(*failed),
                Some(Entry::Ready {
                    image,
                    uploaded,
                    seen,
                    edge,
                    sharper,
                    previous,
                    ..
                }) => {
                    *seen = self.frame;
                    if !want.in_view {
                        continue;
                    }
                    if want.edge > *edge && sharper.is_none() && decoding < DECODES_IN_FLIGHT {
                        decoding += 1;
                        *sharper = Some(want.edge);
                        asked.decode.push(want.hash);
                    }
                    if !*uploaded && asked.uploads < UPLOADS_PER_FRAME {
                        *uploaded = true;
                        asked.uploads += 1;
                        // The copy it replaced is no longer painted.
                        self.drops.extend(previous.take());
                    }
                    if *uploaded {
                        ImagePaint::Ready(image.clone())
                    } else if let Some(previous) = previous {
                        asked.deferred = true;
                        ImagePaint::Ready(previous.clone())
                    } else {
                        asked.deferred = true;
                        ImagePaint::Waiting
                    }
                }
            };
            if want.in_view {
                asked.paints.insert(want.hash, paint);
            }
        }
        self.evict();
        asked
    }

    fn evict(&mut self) {
        while self.held > CACHE_BYTES {
            let oldest = self
                .entries
                .iter()
                .filter_map(|(hash, entry)| match entry {
                    Entry::Ready { seen, .. } if *seen < self.frame => Some((*seen, *hash)),
                    _ => None,
                })
                .min();
            let Some((_, hash)) = oldest else {
                return;
            };
            self.remove(hash);
        }
    }

    fn remove(&mut self, hash: ImageHash) {
        if let Some(Entry::Ready {
            image,
            bytes,
            uploaded,
            previous,
            ..
        }) = self.entries.remove(&hash)
        {
            self.held -= bytes;
            if uploaded {
                self.drops.push(image);
            }
            self.drops.extend(previous);
        }
    }

    /// Keeps a finished decode, unless its image left the document while
    /// it ran. A sharper copy replaces the one that shows, which paints
    /// until the new one uploads; a sharper copy that fails leaves it.
    pub fn finish(&mut self, hash: ImageHash, decoded: Result<Arc<RenderImage>, Failed>) {
        let bytes_of = |image: &RenderImage| {
            let size = image.size(0);
            size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
        };
        match self.entries.get_mut(&hash) {
            Some(entry @ Entry::Decoding { .. }) => {
                let Entry::Decoding { edge } = *entry else {
                    return;
                };
                *entry = match decoded {
                    Ok(image) => {
                        let bytes = bytes_of(&image);
                        self.held += bytes;
                        Entry::Ready {
                            image,
                            bytes,
                            uploaded: false,
                            seen: self.frame,
                            edge,
                            sharper: None,
                            previous: None,
                        }
                    }
                    Err(failed) => Entry::Failed(failed),
                };
            }
            Some(Entry::Ready {
                image,
                bytes,
                uploaded,
                edge,
                sharper: sharper @ Some(_),
                previous,
                ..
            }) => {
                // A failed one isn't tried again for this size.
                *edge = sharper.take().unwrap_or(*edge);
                let Ok(sharp) = decoded else {
                    return;
                };
                let old = std::mem::replace(image, sharp);
                self.held = self.held - *bytes + bytes_of(image);
                *bytes = bytes_of(image);
                if std::mem::take(uploaded) {
                    // An earlier copy still waiting to go goes now.
                    self.drops.extend(previous.replace(old));
                }
            }
            _ => {}
        }
    }

    pub fn retain(&mut self, live: &HashSet<ImageHash>) {
        let gone: Vec<ImageHash> = self
            .entries
            .keys()
            .filter(|hash| !live.contains(hash))
            .copied()
            .collect();
        for hash in gone {
            self.remove(hash);
            self.entries.remove(&hash);
        }
    }

    fn shown_as(&self, hash: ImageHash) -> ImagePaint {
        match self.entries.get(&hash) {
            Some(Entry::Ready {
                image,
                uploaded: true,
                ..
            }) => ImagePaint::Ready(image.clone()),
            Some(Entry::Failed(failed)) => ImagePaint::Failed(*failed),
            _ => ImagePaint::Waiting,
        }
    }

    fn take_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.drops)
    }

    pub fn orphan(&mut self, cx: &mut App) {
        let uploaded = self.entries.drain().flat_map(|(_, entry)| match entry {
            Entry::Ready {
                image,
                uploaded,
                previous,
                ..
            } => previous
                .into_iter()
                .chain(uploaded.then_some(image))
                .collect(),
            _ => vec![],
        });
        let mut orphans: Vec<Arc<RenderImage>> = self.drops.drain(..).chain(uploaded).collect();
        if orphans.is_empty() {
            return;
        }
        cx.default_global::<Orphans>().0.append(&mut orphans);
    }
}

fn max_edge(scale: f32) -> u32 {
    ((DECODE_EDGE * scale).ceil() as u32).min(DECODE_MAX_EDGE)
}

/// Decodes a file's first frame (a GIF stays still), turns it upright by
/// its EXIF orientation, shrinks it to fit `max_edge` on its longest side,
/// and swaps it to BGRA, as GPUI's own loader does. Runs on the background
/// executor.
pub(crate) fn decode(bytes: &[u8], max_edge: u32) -> Result<RgbaImage, Failed> {
    let mut image = upright(bytes)?;
    if image.width().max(image.height()) > max_edge {
        image = image.thumbnail(max_edge, max_edge);
    }
    let mut pixels = image.into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(pixels)
}

pub(crate) fn upright(bytes: &[u8]) -> Result<DynamicImage, Failed> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| Failed::Undecodable)?;
    // The store's size rule, not the default allocation limit, which
    // would refuse some images the store kept.
    reader.no_limits();
    let mut decoder = reader.into_decoder().map_err(|_| Failed::Undecodable)?;
    if flumen_store::too_large(&decoder) {
        return Err(Failed::Undecodable);
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| Failed::Undecodable)?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn distance(bounds: Bounds<Pixels>, view: Bounds<Pixels>) -> f32 {
    let gap = |lo: Pixels, hi: Pixels, from: Pixels, to: Pixels| {
        f32::from((from - hi).max(lo - to).max(gpui::px(0.)))
    };
    gap(bounds.left(), bounds.right(), view.left(), view.right())
        + gap(bounds.top(), bounds.bottom(), view.top(), view.bottom())
}

impl DocumentEditor {
    /// Images within a view's height of the view decode ahead, nearest first.
    pub(super) fn show_images(
        &mut self,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (HashMap<usize, ImagePaint>, HashMap<ImageHash, ImagePaint>) {
        let document = self.document(cx);
        if self.images.checked != Some(document.rev()) {
            let live: HashSet<ImageHash> = document
                .iter()
                .flat_map(|(block, _)| match block.kind() {
                    BlockKind::Image { image, .. } => vec![image.hash],
                    BlockKind::Card => flumen_model::image_tokens(block.text())
                        .into_iter()
                        .map(|(_, hash)| hash)
                        .collect(),
                    _ => vec![],
                })
                .collect();
            self.images.checked = Some(document.rev());
            self.images.retain(&live);
        }
        let pieces = frame.image_pieces();
        let faces = frame.face_images();
        let view = self.view.page_bounds();
        let reach = f32::from(view.size.height);
        let scale = window.scale_factor();
        let shown = pieces
            .iter()
            .map(|piece| (piece.bounds, piece.hash))
            .chain(faces.iter().map(|(_, bounds, hash)| (*bounds, *hash)));
        // Each file's copy fits the biggest place it shows in.
        let mut edges: HashMap<ImageHash, u32> = HashMap::new();
        for (bounds, hash) in shown.clone() {
            let side = f32::from(bounds.size.width.max(bounds.size.height)) * scale;
            let edge = edges.entry(hash).or_default();
            *edge = (*edge).max(fit_edge(side, scale));
        }
        let mut near: Vec<(f32, ImageHash)> = shown
            .map(|(bounds, hash)| (distance(bounds, view), hash))
            .filter(|(d, _)| *d <= reach)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut listed = HashSet::new();
        let wanted: Vec<Wanted> = near
            .into_iter()
            .filter(|(_, hash)| listed.insert(*hash))
            .map(|(d, hash)| Wanted {
                hash,
                in_view: d == 0.,
                edge: edges.get(&hash).copied().unwrap_or_else(|| max_edge(scale)),
            })
            .collect();
        let asked = match wanted.is_empty() {
            true => Asked::default(),
            false => self.images.frame(&wanted),
        };
        for hash in &asked.decode {
            let edge = edges.get(hash).copied().unwrap_or_else(|| max_edge(scale));
            self.decode_image(*hash, edge, cx);
        }
        if asked.deferred {
            let editor = cx.entity();
            window.on_next_frame(move |_, cx| editor.update(cx, |_, cx| cx.notify()));
        }
        let shown: Vec<(&ImagePiece, ImagePaint)> = pieces
            .iter()
            .filter(|piece| distance(piece.bounds, view) == 0.)
            .filter_map(|piece| Some((piece, asked.paints.get(&piece.hash)?.clone())))
            .collect();
        self.observe_images(frame, &pieces, &asked, cx);
        let uploads = asked.uploads;
        if !pieces.is_empty() {
            Report::record(cx, |report| {
                report.images_shown = true;
                if uploads > 0 {
                    report.image_upload_frames += 1;
                    report.image_uploads_most = report.image_uploads_most.max(uploads);
                }
            });
        }
        // Nothing this frame paints is among these: an evicted copy is out
        // of view, and a forgotten one is in no block.
        let mut drops = self.images.take_drops();
        if let Some(orphans) = cx.try_global::<Orphans>()
            && !orphans.0.is_empty()
        {
            drops.append(&mut cx.global_mut::<Orphans>().0);
        }
        for image in drops {
            let _ = window.drop_image(image);
        }
        let on_faces = faces
            .iter()
            .filter(|(_, bounds, _)| distance(*bounds, view) == 0.)
            .filter_map(|(_, _, hash)| Some((*hash, asked.paints.get(hash)?.clone())))
            .collect();
        let shown = shown
            .into_iter()
            .map(|(piece, paint)| (piece.block, paint))
            .collect();
        (shown, on_faces)
    }

    fn decode_image(&mut self, hash: ImageHash, max_edge: u32, cx: &mut Context<Self>) {
        let Some(path) = self.images.path.clone() else {
            self.images.finish(hash, Err(Failed::Missing));
            cx.notify();
            return;
        };
        let main = std::thread::current().id();
        let decoding = cx.background_executor().spawn(async move {
            let started = Instant::now();
            let decoded = std::fs::read(path(hash))
                .map_err(|_| Failed::Missing)
                .and_then(|bytes| decode(&bytes, max_edge))
                .map(|pixels| Arc::new(RenderImage::new(vec![ImageFrame::new(pixels)])));
            let on_main = std::thread::current().id() == main;
            (decoded, started.elapsed(), on_main)
        });
        cx.spawn(async move |editor, cx| {
            let (decoded, took, on_main): (_, Duration, bool) = decoding.await;
            let _ = editor.update(cx, |editor, cx| {
                editor.images.finish(hash, decoded);
                Report::record(cx, |report| {
                    report.image_decodes.push(took);
                    report.image_decodes_on_main += usize::from(on_main);
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// An image out of view reports what it would paint without an upload.
    fn observe_images(
        &self,
        frame: &Frame,
        pieces: &[ImagePiece],
        asked: &Asked,
        cx: &mut Context<Self>,
    ) {
        let pages = cx.has_global::<PageReport>() && frame.page_starts().is_some();
        let canvas = cx.has_global::<CanvasReport>() && frame.measured() && self.canvas.is_some();
        if !pages && !canvas {
            return;
        }
        let view = self.view.page_bounds();
        let paint = |piece: &ImagePiece| match asked.paints.get(&piece.hash) {
            Some(paint) if distance(piece.bounds, view) == 0. => paint.name(),
            _ => self.images.shown_as(piece.hash).name(),
        };
        let hash = |piece: &ImagePiece| piece.hash.to_hex()[..8].to_owned();
        if pages {
            let lines = pieces
                .iter()
                .map(|piece| ImagePieceLine {
                    block: piece.block,
                    page: piece.on,
                    origin: piece.at,
                    size: [piece.bounds.size.width, piece.bounds.size.height].map(f32::from),
                    hash: hash(piece),
                    paint: paint(piece),
                })
                .collect();
            PageReport::observe_images(cx, lines);
        } else {
            let lines = pieces
                .iter()
                .map(|piece| CanvasImageLine {
                    box_seq: frame.boxes()[piece.on].seq,
                    block: piece.block,
                    size: [piece.bounds.size.width, piece.bounds.size.height].map(f32::from),
                    hash: hash(piece),
                    paint: paint(piece),
                })
                .collect();
            CanvasReport::observe_images(cx, lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(n: u8) -> ImageHash {
        ImageHash::from_bytes([n; 32])
    }

    fn want(n: u8) -> Wanted {
        Wanted {
            hash: hash(n),
            in_view: true,
            edge: 1284,
        }
    }

    fn near(n: u8) -> Wanted {
        Wanted {
            hash: hash(n),
            in_view: false,
            edge: 1284,
        }
    }

    #[test]
    fn a_copy_fits_the_size_it_shows_at() {
        assert_eq!(fit_edge(40., 1.), 256, "small ones share one size");
        assert_eq!(fit_edge(300., 1.), 512);
        assert_eq!(fit_edge(642., 1.), 1024);
        assert_eq!(fit_edge(900., 1.), 1024);
        assert_eq!(fit_edge(1200., 1.), 1284, "never past the cap");
        assert_eq!(fit_edge(900. * 2., 2.), 2048);
        // A hundred photos zoomed out to 120 units hold about 20 MB, where
        // copies sized for the column held about 500 MB.
        let side = fit_edge(120., 1.) as usize;
        assert!(100 * side * side * 4 < 30 << 20);
    }

    #[test]
    fn an_image_shown_bigger_decodes_sharper_and_the_old_copy_paints_meanwhile() {
        let mut images = Images::new(None);
        let small = Wanted {
            edge: 256,
            ..want(1)
        };
        let big = Wanted {
            edge: 1024,
            ..want(1)
        };
        images.frame(&[small]);
        images.finish(hash(1), Ok(copy(256)));
        let asked = images.frame(&[small]);
        assert_eq!(names(&asked, &[1]), ["ready"]);
        assert!(images.frame(&[small]).decode.is_empty(), "fits already");

        let asked = images.frame(&[big]);
        assert_eq!(asked.decode, vec![hash(1)], "a sharper copy");
        assert_eq!(names(&asked, &[1]), ["ready"], "the small one shows");
        assert!(images.frame(&[big]).decode.is_empty(), "asked once");
        images.finish(hash(1), Ok(copy(1024)));
        assert_eq!(images.held, 1024 * 1024 * 4);
        let asked = images.frame(&[big]);
        assert_eq!(names(&asked, &[1]), ["ready"]);
        assert_eq!(
            images.take_drops().len(),
            1,
            "the small copy left the atlas"
        );
        let ImagePaint::Ready(shown) = &asked.paints[&hash(1)] else {
            panic!("ready");
        };
        assert_eq!(shown.size(0).width.0, 1024);

        // Shown small again, the sharp copy stays: nothing decodes.
        assert!(images.frame(&[small]).decode.is_empty());
    }

    #[test]
    fn a_sharper_copy_that_fails_leaves_the_one_that_shows() {
        let mut images = Images::new(None);
        let small = Wanted {
            edge: 256,
            ..want(1)
        };
        let big = Wanted {
            edge: 1024,
            ..want(1)
        };
        images.frame(&[small]);
        images.finish(hash(1), Ok(copy(256)));
        images.frame(&[small]);
        images.frame(&[big]);
        images.finish(hash(1), Err(Failed::Missing));
        let asked = images.frame(&[big]);
        assert_eq!(names(&asked, &[1]), ["ready"]);
        assert!(asked.decode.is_empty(), "not tried again for this size");
    }

    fn copy(side: u32) -> Arc<RenderImage> {
        Arc::new(RenderImage::new(vec![ImageFrame::new(RgbaImage::new(
            side, side,
        ))]))
    }

    fn names(asked: &Asked, of: &[u8]) -> Vec<&'static str> {
        of.iter()
            .map(|n| asked.paints.get(&hash(*n)).map_or("-", ImagePaint::name))
            .collect()
    }

    #[test]
    fn decodes_start_nearest_first_two_at_a_time() {
        let mut images = Images::new(None);
        let asked = images.frame(&[want(1), want(2), near(3)]);
        assert_eq!(asked.decode, vec![hash(1), hash(2)]);
        assert_eq!(names(&asked, &[1, 2, 3]), ["waiting", "waiting", "-"]);
        let asked = images.frame(&[want(1), want(2), near(3)]);
        assert!(asked.decode.is_empty(), "both still run");
        images.finish(hash(1), Ok(copy(4)));
        let asked = images.frame(&[want(1), want(2), near(3)]);
        assert_eq!(
            asked.decode,
            vec![hash(3)],
            "one slot freed, for the one near the view"
        );
        assert_eq!(names(&asked, &[1]), ["ready"]);
    }

    #[test]
    fn one_image_uploads_a_frame_and_the_rest_wait() {
        let mut images = Images::new(None);
        images.frame(&[want(1), want(2)]);
        images.finish(hash(1), Ok(copy(4)));
        images.finish(hash(2), Ok(copy(4)));
        let first = images.frame(&[want(1), want(2)]);
        assert_eq!(first.uploads, 1);
        assert!(first.deferred, "the second asks for the next frame");
        assert_eq!(names(&first, &[1, 2]), ["ready", "waiting"]);
        let second = images.frame(&[want(1), want(2)]);
        assert_eq!(second.uploads, 1);
        assert!(!second.deferred);
        assert_eq!(names(&second, &[1, 2]), ["ready", "ready"]);
        let third = images.frame(&[want(1), want(2)]);
        assert_eq!(third.uploads, 0, "an uploaded image paints for free");
    }

    #[test]
    fn a_ready_image_near_the_view_waits_without_uploading() {
        let mut images = Images::new(None);
        images.frame(&[near(1)]);
        images.finish(hash(1), Ok(copy(4)));
        let asked = images.frame(&[near(1)]);
        assert_eq!(asked.uploads, 0);
        assert!(asked.paints.is_empty());
    }

    #[test]
    fn past_the_budget_the_longest_unseen_out_of_view_go_first() {
        // 3500 x 3500 x 4 bytes is about 46.7 MiB, so four of them pass
        // 160 MiB and three fit.
        let side = 3500;
        let mut images = Images::new(None);
        for n in 1..=4 {
            images.frame(&[want(n)]);
            images.finish(hash(n), Ok(copy(side)));
            let asked = images.frame(&[want(n)]);
            assert_eq!(names(&asked, &[n]), ["ready"], "image {n}");
        }
        assert_eq!(images.held, 3 * side as usize * side as usize * 4);
        let dropped: Vec<_> = images.take_drops();
        assert_eq!(dropped.len(), 1, "image 1 left the atlas");
        assert!(!images.entries.contains_key(&hash(1)));
        let asked = images.frame(&[want(2), want(3), want(4)]);
        assert!(asked.decode.is_empty(), "the three in view stay");
        images.frame(&[want(1)]);
        images.finish(hash(1), Ok(copy(side)));
        images.frame(&[want(1)]);
        assert!(
            !images.entries.contains_key(&hash(2)),
            "2, 3 and 4 were seen together, and 2 sorts first among them"
        );
        assert!(images.entries.contains_key(&hash(1)), "in view, so kept");
    }

    #[test]
    fn a_frame_keeps_what_it_wants_and_decodes_ahead_only_within_the_budget() {
        let side = 3500;
        let mut images = Images::new(None);
        let wanted = [want(1), want(2), want(3), near(4), near(5)];
        let mut decodes = vec![];
        for _ in 0..8 {
            let asked = images.frame(&wanted);
            for hash in asked.decode {
                decodes.push(hash);
                images.finish(hash, Ok(copy(side)));
            }
        }
        assert_eq!(
            decodes,
            vec![hash(1), hash(2), hash(3), hash(4)],
            "each file decodes once, and none ahead of the view past the budget"
        );
        assert!(images.entries.contains_key(&hash(4)), "still wanted");
        assert!(images.take_drops().is_empty(), "nothing left the atlas");
    }

    #[test]
    fn an_image_in_view_is_never_evicted() {
        let side = 4000;
        let mut images = Images::new(None);
        let all: Vec<Wanted> = (1..=4).map(want).collect();
        images.frame(&all);
        for n in 1..=4 {
            images.finish(hash(n), Ok(copy(side)));
        }
        images.frame(&all);
        assert_eq!(
            images.entries.len(),
            4,
            "over the budget, but every one shows"
        );
    }

    #[test]
    fn a_file_no_block_shows_leaves_the_atlas() {
        let mut images = Images::new(None);
        images.frame(&[want(1), want(2)]);
        images.finish(hash(1), Ok(copy(4)));
        images.frame(&[want(1)]);
        images.retain(&HashSet::from([hash(9)]));
        assert_eq!(images.take_drops().len(), 1, "the uploaded copy");
        assert!(
            images.entries.is_empty(),
            "the decode in flight is forgotten"
        );
        images.finish(hash(2), Ok(copy(4)));
        assert!(images.entries.is_empty(), "and its result dropped");
        assert_eq!(images.held, 0);
    }

    #[test]
    fn a_failed_file_paints_its_failure() {
        let mut images = Images::new(None);
        images.frame(&[want(1), want(2)]);
        images.finish(hash(1), Err(Failed::Missing));
        images.finish(hash(2), Err(Failed::Undecodable));
        let asked = images.frame(&[want(1), want(2)]);
        assert_eq!(names(&asked, &[1, 2]), ["missing", "undecodable"]);
        assert!(asked.decode.is_empty(), "never retried in one editor");
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = RgbaImage::from_fn(width, height, |x, _| {
            ::image::Rgba([if x == 0 { 255 } else { 0 }, 0, 200, 255])
        });
        let mut bytes = vec![];
        image
            .write_to(&mut Cursor::new(&mut bytes), ::image::ImageFormat::Png)
            .unwrap();
        bytes
    }

    #[test]
    fn a_decode_shrinks_to_the_cap_and_swaps_to_bgra() {
        let decoded = decode(&png(3000, 1000), 1284).unwrap();
        assert_eq!(decoded.dimensions(), (1284, 428));
        let small = decode(&png(40, 20), 1284).unwrap();
        assert_eq!(small.dimensions(), (40, 20), "never grown");
        assert_eq!(
            small.get_pixel(0, 0).0,
            [200, 0, 255, 255],
            "red and blue swap"
        );
        assert_eq!(decode(b"not an image", 1284), Err(Failed::Undecodable));
        assert_eq!(max_edge(1.), 1284);
        assert_eq!(max_edge(1.25), 1605);
        assert_eq!(max_edge(2.), 2048);
    }
}
