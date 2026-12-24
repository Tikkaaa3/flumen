use crate::i18n::{tr, trc, tx};
use std::path::PathBuf;

use flumen_model::{Edit, Image, ImageAt, ImageFit, ImageWidth, NewImage, Selected};
use flumen_store::{ImageStore, PutError, png_from_bmp, read_image_file};
use gpui::{
    ClipboardEntry, ClipboardItem, Context, ImageFormat, PathPromptOptions, Pixels, Point, Window,
};

use super::DocumentEditor;
use super::capture::Did;
use crate::images::Images;
use crate::open_file::IMAGES;
use crate::platform::{FILES_COME_WITH_NAMES, png_from_tiff};
use crate::replay::probing;

/// A new canvas image is its natural width in units, up to this.
const CANVAS_WIDTH: f32 = 640.;

/// How wide a Pages image shows when it lands at its own pixel width,
/// kept inside the sheet's column.
pub fn page_image_width(image: Image) -> f32 {
    let own = ImageWidth::clamped(image.size.width.get() as f32).expect("a pixel width");
    let room = super::surface::Surface::a4().room();
    f32::from(room.image(image, ImageFit::Own(own)).width)
}

/// How wide a canvas image box is when it lands.
pub fn canvas_image_width(image: Image) -> f32 {
    (image.size.width.get() as f32).min(CANVAS_WIDTH)
}
const STACK_GAP: f32 = 24.;
/// What the foot calls an image from the clipboard, which has no name.
const PASTED: &str = tx("the pasted image");

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Offered {
    /// Bytes from the clipboard in a format the store keeps as it is.
    Encoded(Vec<u8>),
    /// A clipboard bitmap, which GPUI hands over as a BMP and the store
    /// keeps as PNG.
    Bitmap(Vec<u8>),
    /// A clipboard picture in the form a Mac's apps copy, which the system
    /// makes PNG.
    Tiff(Vec<u8>),
    File(PathBuf),
}

impl Offered {
    fn name(&self) -> String {
        match self {
            Offered::File(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            Offered::Encoded(_) | Offered::Bitmap(_) | Offered::Tiff(_) => tr(PASTED).to_owned(),
        }
    }
}

/// What a paste offers: nothing when the clipboard holds text, which wins,
/// so cells copied from Excel still paste as text. The names of copied files
/// are no such text.
pub(super) fn offered_by(item: &ClipboardItem) -> Vec<Offered> {
    let entries = item.entries().iter();
    let names = FILES_COME_WITH_NAMES
        && (entries.clone()).any(|entry| matches!(entry, ClipboardEntry::ExternalPaths(_)));
    let text = (entries.clone())
        .any(|entry| matches!(entry, ClipboardEntry::String(string) if !string.text().is_empty()));
    if text && !names {
        return vec![];
    }
    item.entries()
        .iter()
        .flat_map(|entry| match entry {
            ClipboardEntry::Image(image) if image.format == ImageFormat::Bmp => {
                vec![Offered::Bitmap(image.bytes.clone())]
            }
            ClipboardEntry::Image(image) if image.format == ImageFormat::Tiff => {
                vec![Offered::Tiff(image.bytes.clone())]
            }
            ClipboardEntry::Image(image) => vec![Offered::Encoded(image.bytes.clone())],
            ClipboardEntry::ExternalPaths(paths) => {
                paths.paths().iter().cloned().map(Offered::File).collect()
            }
            ClipboardEntry::String(_) => vec![],
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Landing {
    /// Pages: the selection. A canvas: the first image's top-left at a
    /// pending click, else the first image centred in the view.
    Paste,
    /// A window point. Pages: the caret moves there first. A canvas: the
    /// first image centred on it.
    Drop(Point<Pixels>),
    /// The toolbar's picker. Pages: the selection. A canvas: the first
    /// image centred in the view.
    Button,
}

/// Where an add's images go, fixed when it starts, since the view and a
/// pending click can change while the files are stored.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    /// Pages, at the selection when the files are stored.
    Text,
    TopLeft([f32; 2]),
    Centre([f32; 2]),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Skip {
    NotAnImage,
    TooLarge,
    Unreadable,
    /// Read whole, yet its copy couldn't be written, as on a full disk.
    Unsaved,
}

impl Skip {
    const ALL: [Skip; 4] = [
        Skip::NotAnImage,
        Skip::TooLarge,
        Skip::Unreadable,
        Skip::Unsaved,
    ];

    fn said(self) -> &'static str {
        match self {
            Skip::NotAnImage => tr("Not an image"),
            Skip::TooLarge => tr("Too large to show"),
            Skip::Unreadable => tr("Couldn\u{2019}t be read"),
            Skip::Unsaved => tr("Couldn\u{2019}t be saved"),
        }
    }
}

type Stored = Vec<Result<Image, (Skip, String)>>;

/// The intakes this editor has finished, for a replay step to wait on.
#[derive(Default)]
pub struct Intakes {
    /// The intakes begun, so a closed tab can keep its editor until each
    /// one has landed.
    pub started: u64,
    pub finished: u64,
    /// The last one's error, when it stored images that didn't land.
    pub refused: Option<String>,
}

/// Reads and stores each offered thing, in order. Run on the background
/// executor: a put hashes the bytes and syncs a new file.
fn store_all(store: &ImageStore, offered: Vec<Offered>) -> Stored {
    offered
        .into_iter()
        .map(|offered| {
            let name = offered.name();
            let bytes = match offered {
                Offered::Encoded(bytes) => Ok(bytes),
                Offered::Bitmap(bmp) => png_from_bmp(&bmp),
                Offered::Tiff(tiff) => Ok(png_from_tiff(&tiff).unwrap_or(tiff)),
                Offered::File(path) => read_image_file(&path),
            };
            let skip = |error, io| match error {
                PutError::NotAnImage => Skip::NotAnImage,
                PutError::TooLarge => Skip::TooLarge,
                PutError::Io(_) => io,
            };
            // An I/O error reading the file is the file's; one storing the
            // bytes that were read is the data folder's, such as a full disk.
            let bytes = bytes.map_err(|error| (skip(error, Skip::Unreadable), name.clone()))?;
            store
                .put(&bytes)
                .map_err(|error| (skip(error, Skip::Unsaved), name))
        })
        .collect()
}

fn skipped_text(skipped: &[(Skip, String)]) -> Option<String> {
    let said: Vec<String> = Skip::ALL
        .into_iter()
        .filter_map(|skip| {
            let names: Vec<&str> = skipped
                .iter()
                .filter(|(s, _)| *s == skip)
                .map(|(_, name)| name.as_str())
                .collect();
            (!names.is_empty()).then(|| {
                trf!(
                    "{why}: {files}",
                    why = skip.said(),
                    files = names.join(trc("list separator", ", "))
                )
            })
        })
        .collect();
    (!said.is_empty()).then(|| said.join(". "))
}

fn canvas_origins(place: Place, sizes: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let [width, height] = sizes.first().copied().unwrap_or_default();
    let [x, mut y] = match place {
        Place::Centre([x, y]) => [x - width / 2., y - height / 2.],
        Place::TopLeft(at) => at,
        Place::Text => unreachable!("a canvas add has a canvas place"),
    };
    sizes
        .iter()
        .map(|[_, height]| {
            let origin = [x, y];
            y += height + STACK_GAP;
            origin
        })
        .collect()
}

impl DocumentEditor {
    /// A drop on Pages moves the caret to the drop point first.
    pub(super) fn take_images(
        &mut self,
        offered: Vec<Offered>,
        landing: Landing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if offered.is_empty() {
            return;
        }
        // Images added inside a composition would split it, and a drop
        // would move the caret away from it, so the IME's text would land
        // twice. They wait for the composition to end.
        if self.marked.is_some() {
            // Counted while they wait, so closing the note meanwhile asks
            // about them as about any image being added.
            self.intakes.started += 1;
            return self.after_composition(window, cx, move |editor, window, cx| {
                editor.intakes.started -= 1;
                editor.take_images(offered, landing, window, cx)
            });
        }
        self.intakes.started += 1;
        let place = self.place(landing, window, cx);
        let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            self.intake_done(Err("no image store is open".into()));
            return;
        };
        let stored = cx
            .background_executor()
            .spawn(async move { store_all(&store, offered) });
        cx.spawn_in(window, async move |editor, cx| {
            let stored = stored.await;
            let _ = editor.update_in(cx, |editor, window, cx| {
                editor.land_stored(stored, place, window, cx)
            });
        })
        .detach();
    }

    pub(super) fn pick_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(paths) = self.answered_pick.take() {
            let offered = paths.into_iter().map(Offered::File).collect();
            return self.take_images(offered, Landing::Button, window, cx);
        }
        if probing(cx) {
            // A dialog would wait for a person the replay doesn't have.
            eprintln!("replay: the image picker opens only for a pick step");
            return;
        }
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Add").into()),
        };
        let picked = crate::platform::prompt_for_paths(options, &IMAGES, window, cx);
        cx.spawn_in(window, async move |editor, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = editor.update_in(cx, |editor, window, cx| {
                let offered = paths.into_iter().map(Offered::File).collect();
                editor.take_images(offered, Landing::Button, window, cx)
            });
        })
        .detach();
    }

    pub(super) fn drop_files(
        &mut self,
        paths: Vec<PathBuf>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let offered = paths.into_iter().map(Offered::File).collect();
        self.take_images(offered, Landing::Drop(at), window, cx);
    }

    /// **Add cover** and **Change cover**: a picker for one image, which
    /// is stored with the note's other images and shows above its title,
    /// its middle in view.
    pub fn pick_cover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(paths) = self.answered_pick.take() {
            return self.take_cover(paths.into_iter().next(), window, cx);
        }
        if probing(cx) {
            eprintln!("replay: the cover picker opens only for a pick step");
            return;
        }
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Use as cover").into()),
        };
        let picked = crate::platform::prompt_for_paths(options, &IMAGES, window, cx);
        cx.spawn_in(window, async move |editor, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = editor.update_in(cx, |editor, window, cx| {
                editor.take_cover(paths.into_iter().next(), window, cx)
            });
        })
        .detach();
    }

    fn take_cover(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = path else {
            return;
        };
        self.intakes.started += 1;
        let Some(store) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            self.intake_done(Err("no image store is open".into()));
            return;
        };
        let stored = cx
            .background_executor()
            .spawn(async move { store_all(&store, vec![Offered::File(path)]) });
        cx.spawn_in(window, async move |editor, cx| {
            let stored = stored.await;
            let _ = editor.update(cx, |editor, cx| {
                let outcome = match stored.into_iter().next() {
                    Some(Ok(image)) => {
                        let cover = flumen_model::Cover::new(image.hash, 0.5);
                        editor.set_cover(Some(cover), cx);
                        Ok(())
                    }
                    Some(Err(skip)) => {
                        let said = skipped_text(&[skip]).unwrap_or_default();
                        editor.say(Did::Skipped(said.clone().into()), cx);
                        Err(said)
                    }
                    None => Ok(()),
                };
                editor.intake_done(outcome);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn answer_pick(&mut self, paths: Vec<PathBuf>) {
        self.answered_pick = Some(paths);
    }

    pub fn intakes(&self) -> &Intakes {
        &self.intakes
    }

    /// Whether images are still being stored for this note. Dropping the
    /// editor now would lose them, because they land through it.
    pub fn intake_pending(&self) -> bool {
        self.intakes.started > self.intakes.finished
    }

    fn place(&mut self, landing: Landing, window: &mut Window, cx: &mut Context<Self>) -> Place {
        let centre = self.view.to_page(self.view.viewport().center()).coords();
        match (self.canvas.is_some(), landing) {
            (false, Landing::Drop(at)) => {
                let frame = self.fresh_frame(window, cx);
                if let Some((spot, affinity)) = frame.hit(self.view.to_page(at)) {
                    let caret = flumen_model::Point {
                        block: frame.id(spot.block),
                        offset: spot.offset,
                    };
                    self.move_head(caret, false, affinity, cx);
                }
                Place::Text
            }
            (false, _) => Place::Text,
            (true, Landing::Paste) => self
                .pending()
                .map_or(Place::Centre(centre), |at| Place::TopLeft(at.coords())),
            (true, Landing::Drop(at)) => Place::Centre(self.view.to_page(at).coords()),
            (true, Landing::Button) => Place::Centre(centre),
        }
    }

    fn land_stored(
        &mut self,
        stored: Stored,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A composition begun while the images were stored ends first.
        if self.marked.is_some() {
            return self.after_composition(window, cx, move |editor, window, cx| {
                editor.land_stored(stored, place, window, cx)
            });
        }
        let mut images = vec![];
        let mut skipped = vec![];
        for one in stored {
            match one {
                Ok(image) => images.push(image),
                Err(skip) => skipped.push(skip),
            }
        }
        let said = skipped_text(&skipped);
        if let Some(said) = &said {
            self.say(Did::Skipped(said.clone().into()), cx);
        }
        let landed = images.is_empty() || {
            self.begin_input();
            self.land_in_card(&images, window, cx) || self.add_images(&images, place, window, cx)
        };
        if probing(cx) {
            let hashes: Vec<String> = images.iter().map(|i| i.hash.to_hex()).collect();
            println!(
                "image-intake added={} landed={landed} hashes={} skipped={} strip=\"{}\"",
                images.len(),
                if hashes.is_empty() {
                    "-".into()
                } else {
                    hashes.join(",")
                },
                skipped.len(),
                said.as_deref().unwrap_or(""),
            );
        }
        self.intake_done(match landed {
            true => Ok(()),
            false => Err(format!("{} stored images did not land", images.len())),
        });
    }

    fn add_images(
        &mut self,
        images: &[Image],
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let natural = |image: &Image| image.size.width.get() as f32;
        if place == Place::Text {
            let room = self.surface.room();
            let images: Vec<NewImage> = images
                .iter()
                .map(|&image| {
                    let own = ImageWidth::clamped(natural(&image)).expect("a pixel width");
                    NewImage {
                        image,
                        width: f32::from(room.image(image, ImageFit::Own(own)).width),
                    }
                })
                .collect();
            return self.apply(
                |doc, at| {
                    Some(Edit::AddImages {
                        images,
                        at: ImageAt::Text(doc.range(at.anchor, at.head)?),
                    })
                },
                window,
                cx,
            );
        }
        let images: Vec<NewImage> = images
            .iter()
            .map(|&image| NewImage {
                image,
                width: natural(&image).min(CANVAS_WIDTH),
            })
            .collect();
        let sizes: Vec<[f32; 2]> = images
            .iter()
            .map(|new| [new.width, new.width * new.image.size.aspect()])
            .collect();
        let edit = Edit::AddImages {
            at: ImageAt::Canvas(canvas_origins(place, &sizes)),
            images,
        };
        // The box being written in is left first, so an emptied one goes,
        // as a click away from it does.
        self.leave(&Selected::Nothing, window, cx);
        self.commit(self.canvas_selected(), edit, window, cx)
    }

    fn intake_done(&mut self, outcome: Result<(), String>) {
        self.intakes.finished += 1;
        self.intakes.refused = outcome.err();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ExternalPaths, Image as ClipboardImage};

    #[test]
    fn text_on_the_clipboard_wins_over_an_image() {
        let png = ClipboardEntry::Image(ClipboardImage::from_bytes(ImageFormat::Png, vec![1]));
        let text = ClipboardItem {
            entries: vec![
                ClipboardItem::new_string("a\tb".into()).entries[0].clone(),
                png.clone(),
            ],
        };
        assert_eq!(offered_by(&text), vec![]);
        let image = ClipboardItem { entries: vec![png] };
        assert_eq!(offered_by(&image), vec![Offered::Encoded(vec![1])]);
    }

    /// Finder puts the names of copied files beside them as text.
    #[test]
    fn a_copied_file_wins_over_its_name_where_the_system_adds_it() {
        let item = ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(ExternalPaths(
                    [PathBuf::from("a.png")].into_iter().collect(),
                )),
                ClipboardItem::new_string("a.png".into()).entries[0].clone(),
            ],
        };
        let file = match FILES_COME_WITH_NAMES {
            true => vec![Offered::File("a.png".into())],
            false => vec![],
        };
        assert_eq!(offered_by(&item), file);
    }

    #[test]
    fn a_clipboard_bitmap_and_copied_files_are_offered() {
        let item = ClipboardItem {
            entries: vec![
                ClipboardEntry::Image(ClipboardImage::from_bytes(ImageFormat::Bmp, vec![2])),
                ClipboardEntry::ExternalPaths(ExternalPaths(
                    [PathBuf::from("a.png"), PathBuf::from("b.txt")]
                        .into_iter()
                        .collect(),
                )),
            ],
        };
        assert_eq!(
            offered_by(&item),
            vec![
                Offered::Bitmap(vec![2]),
                Offered::File("a.png".into()),
                Offered::File("b.txt".into())
            ]
        );
    }

    #[test]
    fn the_foot_names_each_skipped_file_under_its_reason() {
        assert_eq!(skipped_text(&[]), None);
        let skipped = [
            (Skip::NotAnImage, "notes.txt".to_owned()),
            (Skip::TooLarge, "huge.png".to_owned()),
            (Skip::NotAnImage, "plan.pdf".to_owned()),
        ];
        assert_eq!(
            skipped_text(&skipped).as_deref(),
            Some("Not an image: notes.txt, plan.pdf. Too large to show: huge.png")
        );
    }

    #[test]
    fn canvas_images_stack_below_the_first_with_a_gap() {
        let sizes = [[200., 100.], [640., 480.]];
        assert_eq!(
            canvas_origins(Place::Centre([500., 300.]), &sizes),
            vec![[400., 250.], [400., 374.]]
        );
        assert_eq!(
            canvas_origins(Place::TopLeft([10., 20.]), &sizes),
            vec![[10., 20.], [10., 144.]]
        );
    }
}
