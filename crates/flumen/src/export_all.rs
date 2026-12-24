//! Settings → Your data → **Export all notes...**: every note as a readable
//! file in a new folder inside the one picked, for other apps and for
//! keeping. A note page is a `.md` file and a note space a `.canvas` file,
//! each in a subfolder for its Flumen folder; images and kept PDFs go once
//! each into one `files` folder at the top; tags, other names (`aliases:`),
//! and details are a page's front matter, and links to notes `[[Title]]`, or
//! `[[Title|text]]` when their text is another. Ink, card schedules,
//! tasks, and a note space's other names and details stay in the backup
//! only: a JSON Canvas file has no place for a note's own fields.
//!
//! What to write is read from the library on the UI thread; documents not
//! in memory load on the storage thread, and the files are written on the
//! background executor. Nothing already in the picked folder is replaced.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flumen_model::{
    Asset, AssetSource, Day, Document, FolderId, ImageHash, Layout, SpaceId, front_matter,
    sanitize_file_stem, vault_canvas, vault_markdown,
};
use flumen_store::{ImageStore, PdfStore, Writer};

use crate::shell::AppLibrary;

/// The folder the files go in, inside the one picked.
const FOLDER: &str = "Flumen notes";
/// The folder images and kept PDFs go in, beside the notes.
const FILES: &str = "files";

/// One note to write.
pub struct NoteOut {
    id: SpaceId,
    layout: Layout,
    /// Its subfolders under the export's folder, each a file name.
    dir: Vec<String>,
    /// Its file name without the extension, free in its folder.
    stem: String,
    tags: Vec<String>,
    /// Its other names and details, which its front matter holds beside
    /// its tags.
    names: Vec<String>,
    details: Vec<(String, String)>,
    /// A note page's cover image, which goes into `files` and its front
    /// matter's `cover:`.
    cover: Option<ImageHash>,
    /// Its document, when it is in memory.
    doc: Option<Document>,
    /// A kept PDF's file in the data folder.
    pdf: Option<PathBuf>,
}

/// Everything to write, and the name each note's links find it by.
pub struct Plan {
    notes: Vec<NoteOut>,
    links: HashMap<SpaceId, String>,
    /// Each note's file, by its path from the export's top, which a note
    /// card's file node names.
    files: HashMap<SpaceId, String>,
    /// Linked PDFs, which stay where they are on disk.
    linked_pdfs: usize,
}

/// What an export wrote.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Exported {
    pub folder: PathBuf,
    pub notes: usize,
    pub images: usize,
    pub pdfs: usize,
    /// Notes that couldn't be written, each with why.
    pub failed: Vec<String>,
    pub linked_pdfs: usize,
}

/// `name` made free among `used` (lowercased): itself, or `name 2`,
/// `name 3`, and so on.
fn free(name: String, used: &mut HashSet<String>) -> String {
    let mut out = name.clone();
    let mut n = 2;
    while !used.insert(out.to_lowercase()) {
        out = format!("{name} {n}");
        n += 1;
    }
    out
}

/// Reads what to write from the library: every note but the Inbox and the
/// Trash, in its folder.
pub fn plan(library: &AppLibrary, data_dir: &Path) -> Plan {
    let pdfs = PdfStore::new(data_dir.join("pdfs"));
    // Each Flumen folder's path as file names, its siblings kept apart.
    let mut dirs: HashMap<FolderId, Vec<String>> = HashMap::new();
    let mut used: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    used.entry(vec![]).or_default().insert(FILES.to_owned());
    fn dir_of(
        library: &AppLibrary,
        id: FolderId,
        dirs: &mut HashMap<FolderId, Vec<String>>,
        used: &mut HashMap<Vec<String>, HashSet<String>>,
        depth: usize,
    ) -> Vec<String> {
        if let Some(dir) = dirs.get(&id) {
            return dir.clone();
        }
        let Some(folder) = library.folder(id) else {
            return vec![];
        };
        let parent = match folder.parent().filter(|p| *p != id && depth < 64) {
            Some(parent) => dir_of(library, parent, dirs, used, depth + 1),
            None => vec![],
        };
        let name = free(
            sanitize_file_stem(folder.name()),
            used.entry(parent.clone()).or_default(),
        );
        let mut dir = parent;
        dir.push(name);
        dirs.insert(id, dir.clone());
        dir
    }
    // A note's file may share a name with a folder beside it, as Obsidian's
    // folder notes do, so notes keep their names apart on their own.
    let mut used_notes: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    let mut notes = vec![];
    let mut linked_pdfs = 0;
    let mut spaces: Vec<_> = library.active().collect();
    spaces.sort_by_key(|s| (s.created_at(), s.id()));
    for space in spaces {
        let pdf = match space.layout() {
            Layout::Pdf => match library.pdf(space.id()) {
                Some(file) if file.is_kept() => Some(pdfs.path(file.hash())),
                _ => {
                    linked_pdfs += 1;
                    continue;
                }
            },
            _ => None,
        };
        let dir = match space.folder() {
            Some(folder) => dir_of(library, folder, &mut dirs, &mut used, 0),
            None => vec![],
        };
        let stem = match &pdf {
            // A kept PDF goes in `files`, named for its note, which is
            // often its file's name.
            Some(_) => pdf_stem(flumen_model::file_stem(space)),
            None => free(
                flumen_model::file_stem(space),
                used_notes.entry(dir.clone()).or_default(),
            ),
        };
        let tags = space
            .tags()
            .iter()
            .filter_map(|t| library.tag(*t))
            .map(|t| t.name().as_str().to_owned())
            .collect();
        notes.push(NoteOut {
            id: space.id(),
            layout: space.layout(),
            dir,
            stem,
            tags,
            names: space
                .names()
                .iter()
                .map(|n| n.as_str().to_owned())
                .collect(),
            details: space
                .details()
                .iter()
                .map(|d| (d.key().to_owned(), d.value().to_owned()))
                .collect(),
            cover: space.cover().map(|cover| cover.image),
            doc: library.document(space.id()).cloned(),
            pdf,
        });
    }
    // A link finds its note by its file's name alone when no other file has
    // that name, and by its path in the export's folder otherwise.
    let mut names: HashMap<String, usize> = HashMap::new();
    for note in notes.iter().filter(|n| n.pdf.is_none()) {
        *names.entry(note.stem.to_lowercase()).or_default() += 1;
    }
    let links = notes
        .iter()
        .filter(|n| n.pdf.is_none())
        .map(|note| {
            let link = match names.get(&note.stem.to_lowercase()) {
                Some(1) => note.stem.clone(),
                _ => {
                    let mut path = note.dir.clone();
                    path.push(note.stem.clone());
                    path.join("/")
                }
            };
            (note.id, link)
        })
        .collect();
    let files = notes
        .iter()
        .map(|note| {
            // A kept PDF goes in `files` at the top.
            let path = match (&note.pdf, note.layout) {
                (Some(_), _) => vec![FILES.to_owned(), format!("{}.pdf", note.stem)],
                (None, layout) => {
                    let ext = if layout == Layout::Canvas {
                        "canvas"
                    } else {
                        "md"
                    };
                    let mut path = note.dir.clone();
                    path.push(format!("{}.{ext}", note.stem));
                    path
                }
            };
            (note.id, path.join("/"))
        })
        .collect();
    Plan {
        notes,
        links,
        files,
        linked_pdfs,
    }
}

/// A kept PDF's name without a `.pdf` its title ends in, so `report.pdf`
/// is written as `report.pdf`, not `report.pdf.pdf`.
fn pdf_stem(stem: String) -> String {
    let cut = stem.len().saturating_sub(4);
    match stem.get(cut..) {
        Some(ext) if cut > 0 && ext.eq_ignore_ascii_case(".pdf") => {
            flumen_model::sanitize_file_stem(&stem[..cut])
        }
        _ => stem,
    }
}

/// Writes `bytes` to a new file at `path`, failing rather than replacing
/// anything, and checks that a file is there after, so a name Windows
/// gives a device never swallows a note.
fn write_new(path: &Path, bytes: &mut dyn std::io::Read) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    std::io::copy(bytes, &mut file)?;
    flumen_store::export::sync_file(&file)?;
    drop(file);
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(()),
        _ => Err(std::io::Error::other("Windows didn't keep it as a file")),
    }
}

/// A free folder for the export inside `into`: `Flumen notes 2026-11-25`,
/// or with a number after it when one has that name.
fn new_folder(into: &Path, today: Day) -> PathBuf {
    let (y, m, d) = today.civil();
    let name = format!("{FOLDER} {y:04}-{m:02}-{d:02}");
    let mut at = into.join(&name);
    let mut n = 2;
    while std::fs::symlink_metadata(&at).is_ok() {
        at = into.join(format!("{name} {n}"));
        n += 1;
    }
    at
}

/// Writes `plan` into a new folder inside `into`, loading each document not
/// in memory through `writer`.
pub async fn run(
    plan: Plan,
    writer: Writer,
    images: Arc<ImageStore>,
    into: PathBuf,
    today: Day,
) -> Result<Exported, String> {
    let meta = std::fs::metadata(&into).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err(trf!("{folder} isn’t a folder", folder = into.display()));
    }
    let root = new_folder(&into, today);
    std::fs::create_dir(&root).map_err(|e| e.to_string())?;
    let files = root.join(FILES);
    let mut out = Exported {
        folder: root.clone(),
        linked_pdfs: plan.linked_pdfs,
        ..Exported::default()
    };
    let mut written: HashSet<String> = HashSet::new();
    let links = plan.links;
    let titles = |id: SpaceId| links.get(&id).cloned();
    let note_files = plan.files;
    let files_of = |id: SpaceId| note_files.get(&id).cloned();
    for note in plan.notes {
        if let Some(pdf) = &note.pdf {
            let name = free(format!("{}.pdf", note.stem), &mut written);
            let copied = std::fs::create_dir_all(&files)
                .and_then(|()| std::fs::File::open(pdf))
                .and_then(|mut from| write_new(&files.join(&name), &mut from));
            match copied {
                Ok(()) => out.pdfs += 1,
                Err(e) => out.failed.push(format!("{name} ({e})")),
            }
            continue;
        }
        let doc = match note.doc {
            Some(doc) => doc,
            None => match writer.load_document(note.id, note.layout).await {
                Ok(doc) => doc,
                Err(e) => {
                    out.failed.push(format!("{} ({e:?})", note.stem));
                    continue;
                }
            },
        };
        let dir = note.dir.iter().fold(root.clone(), |at, part| at.join(part));
        let (text, assets, ext) = match note.layout {
            Layout::Canvas => {
                // A canvas's file nodes name files from the folder's top.
                let (json, assets) =
                    vault_canvas(&doc, FILES, &titles, &files_of, |h| images.sniff_ext(h));
                (json, assets, "canvas")
            }
            _ => {
                let up = "../".repeat(note.dir.len());
                let (md, mut assets) =
                    vault_markdown(&doc, &format!("{up}{FILES}"), &titles, |h| {
                        images.sniff_ext(h)
                    });
                let cover = note.cover.map(|hash| {
                    // Named as the note's own images are, so one that is
                    // also in the text goes into `files` once.
                    let ext = images.sniff_ext(hash).unwrap_or("png");
                    let name = format!("image-{}.{ext}", &hash.to_hex()[..12]);
                    if !assets.iter().any(|asset| asset.file_name == name) {
                        assets.push(Asset {
                            file_name: name.clone(),
                            source: AssetSource::ImageHash(hash),
                        });
                    }
                    format!("{up}{FILES}/{name}")
                });
                let tags: Vec<&str> = note.tags.iter().map(String::as_str).collect();
                let names: Vec<&str> = note.names.iter().map(String::as_str).collect();
                let details: Vec<(&str, &str)> = note
                    .details
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .chain(cover.as_deref().map(|path| ("cover", path)))
                    .collect();
                let front = front_matter(&tags, &names, &details);
                (format!("{front}{md}"), assets, "md")
            }
        };
        let file = dir.join(format!("{}.{ext}", note.stem));
        let wrote = std::fs::create_dir_all(&dir)
            .and_then(|()| write_new(&file, &mut text.as_bytes()))
            .and_then(|()| write_assets(&files, &assets, &images, &mut written, &mut out.images));
        match wrote {
            Ok(()) => out.notes += 1,
            Err(e) => out.failed.push(format!("{}.{ext} ({e})", note.stem)),
        }
    }
    Ok(out)
}

/// Writes each image `assets` names into `files` once, however many notes
/// show it. One that fails isn't counted written, so the next note that
/// shows it tries again.
fn write_assets(
    files: &Path,
    assets: &[Asset],
    images: &ImageStore,
    written: &mut HashSet<String>,
    count: &mut usize,
) -> std::io::Result<()> {
    for asset in assets {
        if !written.insert(asset.file_name.to_lowercase()) {
            continue;
        }
        let wrote = std::fs::create_dir_all(files)
            .and_then(|()| match &asset.source {
                AssetSource::ImageHash(hash) => images.read(*hash),
                AssetSource::Bytes(bytes) => Ok(bytes.clone()),
            })
            .and_then(|bytes| write_new(&files.join(&asset.file_name), &mut bytes.as_slice()));
        if let Err(e) = wrote {
            written.remove(&asset.file_name.to_lowercase());
            // A half-written file of this export's own is in the way of
            // the next try.
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                let _ = std::fs::remove_file(files.join(&asset.file_name));
            }
            return Err(e);
        }
        *count += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pdf_named_for_its_file_keeps_one_extension() {
        assert_eq!(pdf_stem("report.pdf".into()), "report");
        assert_eq!(pdf_stem("Scan.PDF".into()), "Scan");
        assert_eq!(pdf_stem("nul.pdf".into()), "nul_");
        assert_eq!(pdf_stem(".pdf".into()), ".pdf");
        assert_eq!(pdf_stem("Notes".into()), "Notes");
    }

    #[test]
    fn a_new_file_never_replaces_one_and_a_device_name_fails() {
        let dir = std::env::temp_dir().join(format!("flumen-export-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("Plan.md");
        write_new(&at, &mut b"one".as_slice()).unwrap();
        assert!(write_new(&at, &mut b"two".as_slice()).is_err());
        assert_eq!(std::fs::read(&at).unwrap(), b"one");
        // `NUL` is the device, never a file, so writing to it fails rather
        // than look written. (Windows 10 takes `NUL.md` for it too, which
        // `sanitize_file_stem` keeps any note from being named.) A Mac has no
        // such names.
        if cfg!(windows) {
            assert!(write_new(&dir.join("NUL"), &mut b"lost".as_slice()).is_err());
        }
        for name in ["nul.md", "COM1.canvas"] {
            if write_new(&dir.join(name), &mut b"x".as_slice()).is_ok() {
                assert!(std::fs::symlink_metadata(dir.join(name)).unwrap().is_file());
            }
        }
        let safe = dir.join(format!("{}.md", sanitize_file_stem("NUL")));
        write_new(&safe, &mut b"kept".as_slice()).unwrap();
        assert_eq!(std::fs::read(&safe).unwrap(), b"kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_asset_that_failed_is_tried_again() {
        let dir = std::env::temp_dir().join(format!("flumen-export-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = dir.join("files");
        std::fs::create_dir_all(&files).unwrap();
        let images = ImageStore::new(dir.join("data"));
        let asset = |name: &str| Asset {
            file_name: name.into(),
            source: AssetSource::Bytes(b"png".to_vec()),
        };
        let mut written = HashSet::new();
        let mut count = 0;
        // A folder where the file goes makes the write fail.
        std::fs::create_dir(files.join("a.png")).unwrap();
        assert!(
            write_assets(&files, &[asset("a.png")], &images, &mut written, &mut count).is_err()
        );
        assert!(written.is_empty() && count == 0);
        std::fs::remove_dir(files.join("a.png")).unwrap();
        write_assets(&files, &[asset("a.png")], &images, &mut written, &mut count).unwrap();
        assert_eq!(count, 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_are_kept_apart_in_a_folder() {
        let mut used = HashSet::new();
        assert_eq!(free("Plan".into(), &mut used), "Plan");
        assert_eq!(free("plan".into(), &mut used), "plan 2");
        assert_eq!(free("Plan".into(), &mut used), "Plan 3");
    }
}
