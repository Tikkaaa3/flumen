//! **Export...**: one way out for a note. The save dialog lists the note's
//! formats, Markdown on a note page; PNG, SVG, JSON Canvas, and Markdown on a
//! note space; and Flashcards (TSV) while the note has cards, and for PNG and
//! SVG it adds a Background dropdown, Light, Dark, or Transparent. The
//! document loads if it isn't in memory, and rendering and atomic file writes
//! happen on the background executor.

use crate::i18n::{tr, trc, tx};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use flumen_model::{
    Block, BlockKind, Document, Layout, Space, SpaceId, export_cards_tsv, group_cards_tsv_file_name,
};
use flumen_store::ImageStore;
use gpui::{App, Context, Task, TextSystem, Window, WindowTextSystem};

use super::{Notice, SpacesPage, display_title};
use crate::editor::{CanvasBackground, canvas_png, canvas_svg, drawings};
use crate::images::Images;
use crate::loads;
use crate::platform::{self, PathAnswer, SaveAsk, SaveKind};
use crate::replay;
use crate::report;

/// The file format being exported.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ExportFormat {
    Markdown,
    JsonCanvas,
    Svg(CanvasBackground),
    Png(CanvasBackground),
    CardsTsv,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "md",
            ExportFormat::JsonCanvas => "canvas",
            ExportFormat::Svg(_) => "svg",
            ExportFormat::Png(_) => "png",
            ExportFormat::CardsTsv => "tsv",
        }
    }

    /// Its line in the save dialog's "Save as type" list.
    fn kind(self) -> SaveKind {
        let (name, pattern) = match self {
            ExportFormat::Markdown => (tx("Markdown"), "*.md"),
            ExportFormat::JsonCanvas => (tx("JSON Canvas"), "*.canvas"),
            ExportFormat::Svg(_) => (tx("SVG image"), "*.svg"),
            ExportFormat::Png(_) => (tx("PNG image"), "*.png"),
            ExportFormat::CardsTsv => (tx("Flashcards (TSV)"), "*.tsv"),
        };
        SaveKind {
            name,
            pattern,
            extension: self.extension(),
            backdrop: matches!(self, ExportFormat::Svg(_) | ExportFormat::Png(_)),
        }
    }

    /// The same format drawn on `background`, for a picture.
    fn on(self, background: CanvasBackground) -> ExportFormat {
        match self {
            ExportFormat::Svg(_) => ExportFormat::Svg(background),
            ExportFormat::Png(_) => ExportFormat::Png(background),
            other => other,
        }
    }
}

/// A note's formats in the order its save dialog lists them: a note space
/// starts on PNG and a note page on Markdown, and the cards come last while
/// it has some.
pub(super) fn note_formats(layout: Layout, cards: bool) -> Vec<ExportFormat> {
    let light = CanvasBackground::Light;
    let mut formats = match layout {
        Layout::Canvas => vec![
            ExportFormat::Png(light),
            ExportFormat::Svg(light),
            ExportFormat::JsonCanvas,
            ExportFormat::Markdown,
        ],
        Layout::Pages => vec![ExportFormat::Markdown],
        Layout::Pdf => vec![],
    };
    if cards && layout != Layout::Pdf {
        formats.push(ExportFormat::CardsTsv);
    }
    formats
}

/// The format of `formats` a path's extension names. A replay's answer
/// picks one this way, and in the save dialog a name typed with one of the
/// note's extensions wins over "Save as type", so `x.md` is never PNG.
fn format_of(path: &Path, formats: &[ExportFormat]) -> Option<ExportFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    formats.iter().copied().find(|f| f.extension() == ext)
}

/// The format the save dialog's answer asks for: the one the typed name's
/// extension names, else the "Save as type" item at `kind`.
fn chosen_format(path: &Path, kind: usize, formats: &[ExportFormat]) -> ExportFormat {
    format_of(path, formats)
        .or_else(|| formats.get(kind).copied())
        .unwrap_or(formats[0])
}

/// The Background dropdown's items, in `CanvasBackground::ALL`'s order,
/// in the language in use. A background's "Light" is its own entry, apart
/// from the app's light look.
fn backdrops() -> Vec<&'static str> {
    vec![
        trc("background", "Light"),
        trc("background", "Dark"),
        tr("Transparent"),
    ]
}

impl SpacesPage {
    /// Takes what a replayed `export` step answers, as the save dialog
    /// would have: the path, and the background a `background` key picked.
    pub fn answer_export(&mut self, answer: PathAnswer, backdrop: Option<CanvasBackground>) {
        self.answered_export = Some(answer);
        self.answered_backdrop = backdrop;
    }

    /// **Export...**: opens the save dialog with `space`'s formats once its
    /// document is in memory, or exports to the path a replay answered with.
    pub(super) fn start_note_export(
        &mut self,
        space: SpaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_while_exporting(cx) {
            return;
        }
        let library = self.library.read(cx);
        let Some(note) = library.space(space).cloned() else {
            return;
        };
        if note.layout() == Layout::Pdf {
            return;
        }
        if library.document(space).is_none() {
            let loading = loads::load(&self.store, &self.library, space, cx);
            let title = display_title(&note).to_string();
            // Busy while it loads, so a second Export... waits for it.
            self.exporting = true;
            cx.spawn_in(window, async move |page, cx| {
                let loaded = loading.await;
                let _ = page.update_in(cx, |page, window, cx| {
                    page.exporting = false;
                    match loaded {
                        Ok(()) if page.library.read(cx).document(space).is_some() => {
                            page.start_note_export(space, window, cx)
                        }
                        Ok(()) => {}
                        Err(reason) => page.say(
                            trf!(
                                "Couldn’t export \u{201c}{title}\u{201d}: {reason}",
                                title = title,
                                reason = reason
                            ),
                            cx,
                        ),
                    }
                });
            })
            .detach();
            return;
        }
        let cards = library.document(space).is_some_and(|doc| {
            doc.iter()
                .any(|(b, _)| b.kind() == BlockKind::Card && b.has_text())
        });
        let formats = note_formats(note.layout(), cards);
        if let Some(answer) = self.answered_export.take() {
            let backdrop = self.answered_backdrop.take().unwrap_or_default();
            let format = answer
                .as_ref()
                .ok()
                .and_then(|path| format_of(path, &formats))
                .unwrap_or(formats[0])
                .on(backdrop);
            return self.export_at(note, format, answer, cx);
        }
        if replay::probing(cx) {
            // A dialog would wait for a person the replay doesn't have.
            eprintln!("replay: the export dialog opens only for an export step");
            return;
        }
        let ask = SaveAsk {
            title: tx("Export"),
            folder: platform::documents_dir(),
            name: flumen_model::file_stem(&note),
            kinds: formats.iter().map(|f| f.kind()).collect(),
            backdrops: backdrops(),
        };
        // Busy while the dialog is open, so a second one never opens over
        // it; a cancel or a failure clears it.
        self.exporting = true;
        let answer = platform::save_file(platform::Hwnd::try_of(window), ask);
        cx.spawn(async move |page, cx| {
            let saved = answer.recv().await;
            let _ = page.update(cx, |page, cx| {
                page.exporting = false;
                match saved {
                    Ok(Ok(Some(saved))) => {
                        let backdrop = CanvasBackground::ALL
                            .get(saved.backdrop)
                            .copied()
                            .unwrap_or_default();
                        let format = chosen_format(&saved.path, saved.kind, &formats);
                        page.export_at(note, format.on(backdrop), Ok(saved.path), cx);
                    }
                    Ok(Ok(None)) | Err(_) => cx.notify(),
                    Ok(Err(error)) => page.say(
                        trf!("Couldn’t open the save dialog: {error}", error = error),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    /// Exports to the picked path, refusing a file the dialog never asked to
    /// replace.
    fn export_at(
        &mut self,
        space: Space,
        format: ExportFormat,
        answer: PathAnswer,
        cx: &mut Context<Self>,
    ) {
        let extension = format.extension();
        match answer.map_err(|error| trf!("Couldn’t open the save dialog: {error}", error = error))
        {
            Ok(path) => match export_path(path, extension) {
                Ok(path) => self.export_space(space, format, path, cx),
                Err(refusal) => self.say(refusal, cx),
            },
            Err(failed) => self.say(failed, cx),
        }
    }

    /// Exports after `space`'s document loads, when it isn't in memory.
    fn export_space(
        &mut self,
        space: Space,
        format: ExportFormat,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_while_exporting(cx) {
            return;
        }
        self.exporting = true;
        if self.library.read(cx).document(space.id()).is_some() {
            return self.export_loaded(space, format, path, cx);
        }
        let loading = loads::load(&self.store, &self.library, space.id(), cx);
        let title = display_title(&space).to_string();
        cx.spawn(async move |page, cx| {
            let loaded = loading.await;
            let _ = page.update(cx, |page, cx| match loaded {
                Ok(()) => page.export_loaded(space, format, path, cx),
                Err(reason) => page.finish(
                    trf!(
                        "Couldn’t export \u{201c}{title}\u{201d}: {reason}",
                        title = title,
                        reason = reason
                    ),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn export_loaded(
        &mut self,
        space: Space,
        format: ExportFormat,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let (document, card, cards) = {
            let library = self.library.read(cx);
            let Some(document) = library.document(space.id()).cloned() else {
                return self.finish(
                    trf!(
                        "Couldn’t export \u{201c}{title}\u{201d}: its document isn’t open",
                        title = display_title(&space)
                    ),
                    cx,
                );
            };
            let tags: Vec<String> = space
                .tags()
                .iter()
                .filter_map(|id| library.tag(*id))
                .map(|tag| tag.name().as_str().to_owned())
                .collect();
            // Front matter only for a note with other names or details, so
            // every other export stays as it was.
            let front = match space.names().is_empty() && space.details().is_empty() {
                true => String::new(),
                false => {
                    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
                    let names: Vec<&str> = space.names().iter().map(|n| n.as_str()).collect();
                    let details: Vec<(&str, &str)> = space
                        .details()
                        .iter()
                        .map(|d| (d.key(), d.value()))
                        .collect();
                    flumen_model::front_matter(&tags, &names, &details)
                }
            };
            // What the note's cards show, read now, since the picture is
            // drawn off the window's thread.
            let cards = crate::editor::card_shows(library, &document, |_| true);
            (document, Card { tags, front }, cards)
        };
        if format == ExportFormat::CardsTsv
            && !document
                .iter()
                .any(|(b, _)| b.kind() == BlockKind::Card && b.has_text())
        {
            return self.finish(
                trf!(
                    "No flashcards in \u{201c}{title}\u{201d} to export.",
                    title = display_title(&space)
                ),
                cx,
            );
        }
        let Some(images) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            return self.finish(tr("Couldn’t export: no image folder is open").into(), cx);
        };
        let text_system = cx.text_system().clone();
        let title = display_title(&space).to_string();
        let started = Instant::now();
        let writing = write(
            document,
            card,
            cards,
            format,
            path.clone(),
            images,
            text_system,
            cx,
        );
        cx.spawn(async move |page, cx| {
            let result = writing.await;
            let _ = page.update(cx, |page, cx| {
                if replay::probing(cx) {
                    println!(
                        "export space={title:?} path={:?} ok={} ms={} unix-ms={}",
                        path.display().to_string(),
                        result.is_ok(),
                        started.elapsed().as_millis(),
                        report::unix_ms()
                    );
                }
                let line = match &result {
                    Ok(()) => trf!("Exported to {file}", file = path.display()),
                    Err(error) => trf!(
                        "Couldn’t export \u{201c}{title}\u{201d}: {error}",
                        title = title,
                        error = error
                    ),
                };
                page.finish(line, cx);
            });
        })
        .detach();
    }

    /// A Study over a tag or a session's **Export TSV...**: every card of
    /// its notes in one Flashcards (TSV) file, through the save dialog, or
    /// to the path a replay's `answer` step gave. A Study over one note has
    /// its note's **Export...** instead.
    pub(super) fn start_export_multi_cards_tsv(
        &mut self,
        title: String,
        spaces: Vec<SpaceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_while_exporting(cx) {
            return;
        }
        if let Some(answer) = self.answered_export.take() {
            self.answered_backdrop = None;
            match answer
                .map_err(|error| trf!("Couldn’t open the save dialog: {error}", error = error))
            {
                Ok(path) => match export_path(path, "tsv") {
                    Ok(path) => self.export_multi_cards_at(title, spaces, path, cx),
                    Err(refusal) => self.say(refusal, cx),
                },
                Err(failed) => self.say(failed, cx),
            }
            return;
        }
        if replay::probing(cx) {
            eprintln!("replay: the export dialog opens only after an answer step");
            return;
        }
        let file = group_cards_tsv_file_name(&title);
        let kind = ExportFormat::CardsTsv.kind();
        let ask = SaveAsk {
            title: tx("Export TSV"),
            folder: platform::documents_dir(),
            name: file.strip_suffix(".tsv").unwrap_or(&file).to_owned(),
            kinds: vec![kind],
            backdrops: vec![],
        };
        self.exporting = true;
        let answer = platform::save_file(platform::Hwnd::try_of(window), ask);
        cx.spawn(async move |page, cx| {
            let saved = answer.recv().await;
            let _ = page.update(cx, |page, cx| {
                page.exporting = false;
                match saved {
                    Ok(Ok(Some(saved))) => match export_path(saved.path, "tsv") {
                        Ok(path) => page.export_multi_cards_at(title, spaces, path, cx),
                        Err(refusal) => page.say(refusal, cx),
                    },
                    Ok(Ok(None)) | Err(_) => cx.notify(),
                    Ok(Err(error)) => page.say(
                        trf!("Couldn’t open the save dialog: {error}", error = error),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    /// Loads each of `spaces` not in memory, then writes their cards.
    fn export_multi_cards_at(
        &mut self,
        title: String,
        spaces: Vec<SpaceId>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_while_exporting(cx) {
            return;
        }
        self.exporting = true;
        let (open, missing) = {
            let library = self.library.read(cx);
            let open: Vec<SpaceId> = spaces
                .into_iter()
                .filter(|id| {
                    library.space(*id).is_some_and(|s| {
                        s.is_active() && s.layout() != Layout::Pdf && library.may_open(*id)
                    })
                })
                .collect();
            let missing: Vec<SpaceId> = open
                .iter()
                .copied()
                .filter(|id| library.needs_document(*id))
                .collect();
            (open, missing)
        };
        if missing.is_empty() {
            return self.write_multi_cards_tsv(title, open, path, cx);
        }
        let store = self.store.clone();
        let library = self.library.clone();
        cx.spawn(async move |page, cx| {
            for id in missing {
                let loading = cx.update(|cx| loads::load(&store, &library, id, cx));
                let _ = loading.await;
            }
            let _ = page.update(cx, |page, cx| {
                page.write_multi_cards_tsv(title, open, path, cx)
            });
        })
        .detach();
    }

    /// Writes the cards of `spaces`, each with its note's tags, on the
    /// background executor.
    fn write_multi_cards_tsv(
        &mut self,
        title: String,
        spaces: Vec<SpaceId>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let cards: Vec<(Block, Vec<String>)> = {
            let library = self.library.read(cx);
            let mut out = Vec::new();
            for id in spaces {
                let Some(space) = library
                    .space(id)
                    .filter(|s| s.is_active() && library.may_open(id))
                else {
                    continue;
                };
                let Some(doc) = library.document(id) else {
                    continue;
                };
                let tags: Vec<String> = space
                    .tags()
                    .iter()
                    .filter_map(|t| library.tag(*t))
                    .map(|t| t.name().as_str().to_owned())
                    .collect();
                for (block, _) in doc.iter() {
                    if block.kind() == BlockKind::Card && block.has_text() {
                        out.push((block.clone(), tags.clone()));
                    }
                }
            }
            out
        };
        if cards.is_empty() {
            return self.finish(
                trf!(
                    "No flashcards in \u{201c}{title}\u{201d} to export.",
                    title = title
                ),
                cx,
            );
        }
        let at = path.clone();
        let writing = cx.background_executor().spawn(async move {
            let refs: Vec<(&Block, Vec<String>)> =
                cards.iter().map(|(b, tags)| (b, tags.clone())).collect();
            flumen_store::write_atomic(&at, export_cards_tsv(&refs).as_bytes())
        });
        cx.spawn(async move |page, cx| {
            let result = writing.await;
            let _ = page.update(cx, |page, cx| {
                if replay::probing(cx) {
                    println!(
                        "export-cards title={title:?} path={:?} ok={}",
                        path.display().to_string(),
                        result.is_ok()
                    );
                }
                let line = match result {
                    Ok(()) => trf!("Exported cards to {file}", file = path.display()),
                    Err(error) => trf!("Couldn’t export cards: {error}", error = error),
                };
                page.finish(line, cx);
            });
        })
        .detach();
    }

    fn refuse_while_exporting(&mut self, cx: &mut Context<Self>) -> bool {
        if self.exporting {
            self.say(
                tr("Couldn’t export: another export is already running").into(),
                cx,
            );
        }
        self.exporting
    }

    fn finish(&mut self, line: String, cx: &mut Context<Self>) {
        self.exporting = false;
        self.say(line, cx);
    }

    fn say(&mut self, line: String, cx: &mut Context<Self>) {
        self.workspace
            .update(cx, |workspace, cx| workspace.set_bar_open(true, cx));
        self.notice = Some(Notice::Export(line));
        cx.notify();
    }
}

/// Picks the exported file's path: exactly the save dialog's path, or that
/// path with `extension` added when it has none and nothing there would be
/// replaced. A dialog that sees no extension checked a name without one, so
/// adding one itself must not overwrite a file or folder it never asked
/// about.
fn export_path(path: PathBuf, extension: &str) -> Result<PathBuf, String> {
    if path.extension().is_some() {
        return Ok(path);
    }
    let mut candidate = path;
    candidate.set_extension(extension);
    let sibling_exists = match extension {
        "canvas" => flumen_store::canvas_files_dir(&candidate).exists(),
        "md" => flumen_store::files_dir(&candidate).exists(),
        _ => false,
    };
    if candidate.exists() || sibling_exists {
        let name = candidate
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr("The file").into());
        return Err(trf!(
            "{name} already exists. Pick it in the dialog to replace it.",
            name = name
        ));
    }
    Ok(candidate)
}

/// What an export writes of a note besides its document: its tags, for
/// flashcards, and its front matter, for Markdown.
struct Card {
    tags: Vec<String>,
    front: String,
}

/// Writes the requested format on the background executor using `flumen-store`'s
/// atomic staging/write flow so failed exports never clobber existing files.
#[expect(clippy::too_many_arguments, reason = "what one export writes from")]
fn write(
    document: Document,
    card: Card,
    cards: crate::editor::CardsShown,
    format: ExportFormat,
    path: PathBuf,
    images: Arc<ImageStore>,
    text_system: Arc<TextSystem>,
    cx: &App,
) -> Task<io::Result<()>> {
    cx.background_executor().spawn(async move {
        match format {
            ExportFormat::JsonCanvas => flumen_store::export_canvas(&path, &document, &images),
            ExportFormat::Markdown => {
                let text_system = WindowTextSystem::new(text_system);
                let drawings: Vec<flumen_model::Drawing> =
                    drawings(&document, &text_system, |hash| images.read(hash).ok())
                        .into_iter()
                        .map(|drawing| flumen_model::Drawing {
                            after: drawing.after,
                            png: drawing.png,
                        })
                        .collect();
                flumen_store::export_markdown(&path, &document, &card.front, drawings, &images)
            }
            ExportFormat::Svg(background) => {
                let text_system = WindowTextSystem::new(text_system);
                let svg = canvas_svg(&document, &text_system, background, &cards, |hash| {
                    images.read(hash).ok()
                });
                flumen_store::write_atomic(&path, svg.as_bytes())
            }
            ExportFormat::Png(background) => {
                let text_system = WindowTextSystem::new(text_system);
                let png = canvas_png(&document, &text_system, background, &cards, |hash| {
                    images.read(hash).ok()
                })
                .map_err(io::Error::other)?;
                flumen_store::write_atomic(&path, &png)
            }
            ExportFormat::CardsTsv => {
                let cards: Vec<(&Block, Vec<String>)> = document
                    .iter()
                    .map(|(block, _)| block)
                    .filter(|b| b.kind() == BlockKind::Card && b.has_text())
                    .map(|b| (b, card.tags.clone()))
                    .collect();
                let tsv = export_cards_tsv(&cards);
                flumen_store::write_atomic(&path, tsv.as_bytes())
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_extension_wins_over_the_type_picked() {
        let formats = note_formats(Layout::Canvas, true);
        let light = CanvasBackground::Light;
        // PNG picked, `x.md` typed: Markdown.
        assert_eq!(
            chosen_format(Path::new("x.md"), 0, &formats),
            ExportFormat::Markdown
        );
        assert_eq!(
            chosen_format(Path::new("x.CANVAS"), 0, &formats),
            ExportFormat::JsonCanvas
        );
        assert_eq!(
            chosen_format(Path::new("x.tsv"), 1, &formats),
            ExportFormat::CardsTsv
        );
        // No extension, or one the note has no format for: the type picked.
        assert_eq!(
            chosen_format(Path::new("x"), 1, &formats),
            ExportFormat::Svg(light)
        );
        assert_eq!(
            chosen_format(Path::new("x.txt"), 0, &formats),
            ExportFormat::Png(light)
        );
        let page = note_formats(Layout::Pages, false);
        assert_eq!(
            chosen_format(Path::new("x.png"), 0, &page),
            ExportFormat::Markdown
        );
    }

    #[test]
    fn a_picked_path_gets_extension_only_when_nothing_would_be_replaced() {
        let base = std::env::temp_dir().join(format!("flumen-export-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        assert_eq!(
            export_path(base.join("Plan"), "md"),
            Ok(base.join("Plan.md"))
        );
        assert_eq!(
            export_path(base.join("Sketch"), "svg"),
            Ok(base.join("Sketch.svg"))
        );
        assert_eq!(
            export_path(base.join("Sketch"), "png"),
            Ok(base.join("Sketch.png"))
        );

        std::fs::write(base.join("Plan.md"), b"keep me").unwrap();
        assert_eq!(
            export_path(base.join("Plan"), "md"),
            Err("Plan.md already exists. Pick it in the dialog to replace it.".into())
        );

        std::fs::write(base.join("Sketch.svg"), b"<svg/>").unwrap();
        assert_eq!(
            export_path(base.join("Sketch"), "svg"),
            Err("Sketch.svg already exists. Pick it in the dialog to replace it.".into())
        );

        std::fs::create_dir_all(base.join("Board files")).unwrap();
        assert_eq!(
            export_path(base.join("Board"), "md"),
            Err("Board.md already exists. Pick it in the dialog to replace it.".into())
        );
        // Self-contained SVG/PNG exports do not write a sibling "Board files" folder.
        assert_eq!(
            export_path(base.join("Board"), "svg"),
            Ok(base.join("Board.svg"))
        );

        assert_eq!(
            export_path(base.join("Plan.md"), "md"),
            Ok(base.join("Plan.md"))
        );
        assert_eq!(
            export_path(base.join("Plan.txt"), "md"),
            Ok(base.join("Plan.txt"))
        );

        std::fs::remove_dir_all(&base).unwrap();
    }
}
