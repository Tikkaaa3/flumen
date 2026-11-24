//! Exporting a Space from its menu: as Markdown, or for a note space (Canvas),
//! as JSON Canvas, lossless SVG, or full-canvas PNG with a Light paper, Dark,
//! or Transparent background. The save picker picks the path, the document
//! loads if it isn't in memory, and rendering + atomic file writes happen on
//! the background executor.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use focus_model::{
    Block, BlockKind, Document, Space, SpaceId, cards_tsv_file_name, export_cards_tsv,
    group_cards_tsv_file_name, parse_cards_tsv,
};
use focus_store::ImageStore;
use gpui::{
    AnyElement, App, ClickEvent, Context, PathPromptOptions, Role, SharedString, Task, TextSystem,
    Window, WindowTextSystem, div, prelude::*, px, rgb,
};

use super::tags::{Control, Popover};
use super::{Notice, SpacesPage, display_title};
use crate::editor::{CanvasBackground, canvas_png, canvas_svg, drawings};
use crate::images::Images;
use crate::loads;
use crate::platform::{self, PathAnswer};
use crate::replay::{self, probe};
use crate::report;
use crate::theme::Theme;

/// Which visual canvas export format the background picker is choosing for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum VisualFormat {
    Svg,
    Png,
}

impl VisualFormat {
    pub(super) fn title(self) -> &'static str {
        match self {
            VisualFormat::Svg => "Export as SVG",
            VisualFormat::Png => "Export as PNG",
        }
    }

    pub(super) fn extension(self) -> &'static str {
        match self {
            VisualFormat::Svg => "svg",
            VisualFormat::Png => "png",
        }
    }

    pub(super) fn with_background(self, bg: CanvasBackground) -> ExportFormat {
        match self {
            VisualFormat::Svg => ExportFormat::Svg(bg),
            VisualFormat::Png => ExportFormat::Png(bg),
        }
    }
}

/// Which menu opened the visual canvas export background picker.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum ExportAnchor {
    NoteMenu,
    RowMenu,
}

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

    fn suggested_name(self, space: &Space) -> String {
        match self {
            ExportFormat::Markdown => focus_model::file_name(space),
            ExportFormat::JsonCanvas => focus_model::canvas_file_name(space),
            ExportFormat::Svg(_) => focus_model::svg_file_name(space),
            ExportFormat::Png(_) => focus_model::png_file_name(space),
            ExportFormat::CardsTsv => cards_tsv_file_name(space),
        }
    }
}

impl SpacesPage {
    /// Takes what a replayed `export` step answers, as the save picker
    /// would have.
    pub fn answer_export(&mut self, answer: PathAnswer) {
        self.answered_export = Some(answer);
    }

    /// Opens the background picker popover for SVG/PNG canvas export, or
    /// proceeds immediately when a replay already answered the save picker.
    pub(super) fn open_visual_export(
        &mut self,
        space: SpaceId,
        format: VisualFormat,
        anchor: ExportAnchor,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.answered_export.is_some() {
            return self.start_export(
                space,
                format.with_background(CanvasBackground::Light),
                by_key,
                window,
                cx,
            );
        }
        if self.refuse_while_exporting(cx) {
            self.close_popover(by_key, window, cx);
            return;
        }
        self.popover = Some(Popover::ExportVisual {
            space,
            format,
            anchor,
        });
        self.controls.focus(Control::ExportBg(0), window, cx);
        cx.notify();
    }

    /// The background choice popover for **Export as SVG** / **Export as PNG**.
    pub(super) fn export_bg_menu(
        &mut self,
        space: SpaceId,
        format: VisualFormat,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (hover, selected, border, muted, text) = (
            theme.hover,
            theme.selected,
            theme.border,
            theme.muted,
            theme.text,
        );
        let items: Vec<AnyElement> = CanvasBackground::ALL
            .into_iter()
            .enumerate()
            .map(|(k, bg)| {
                let handle = self.controls.handle(Control::ExportBg(k), cx);
                let swatch = bg_swatch(bg, border);
                let id = SharedString::from(format!(
                    "export-{}-bg-{}",
                    format.extension(),
                    bg.key()
                ));
                div()
                    .id(id.clone())
                    .role(Role::MenuItem)
                    .aria_label(bg.label())
                    .track_focus(&handle)
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .hover(move |s| s.bg(hover))
                    .focus(move |s| s.bg(selected))
                    .child(swatch)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(text)
                                    .child(bg.label()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(bg.detail()),
                            ),
                    )
                    .child(probe(
                        match bg {
                            CanvasBackground::Light => "export-bg-light",
                            CanvasBackground::Dark => "export-bg-dark",
                            CanvasBackground::Transparent => "export-bg-transparent",
                        },
                        0,
                    ))
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, event: &ClickEvent, window, cx| {
                        let by_key = matches!(event, ClickEvent::Keyboard(_));
                        page.start_export(space, format.with_background(bg), by_key, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();

        div()
            .id("export-bg-menu")
            .role(Role::Menu)
            .aria_label(format.title())
            .flex()
            .flex_col()
            .w(px(224.))
            .gap(px(2.))
            .child(
                div()
                    .px(px(8.))
                    .pt(px(4.))
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(border)
                    .mb(px(2.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child(format.title()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .child("Choose background"),
                    ),
            )
            .children(items)
            .into_any_element()
    }

    /// Opens the save picker for `space`, or exports to the path a replay
    /// answered with.
    pub(super) fn start_export(
        &mut self,
        space: SpaceId,
        format: ExportFormat,
        by_key: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popover(by_key, window, cx);
        let answered = self.answered_export.take();
        if self.refuse_while_exporting(cx) {
            return;
        }
        let Some(space) = self.library.read(cx).space(space).cloned() else {
            return;
        };
        if let Some(answer) = answered {
            return self.export_at(space, format, answer, cx);
        }
        if replay::probing(cx) {
            // A dialog would wait for a person the replay doesn't have.
            eprintln!("replay: the export picker opens only for an export step");
            return;
        }
        let directory = platform::documents_dir();
        let suggested = format.suggested_name(&space);
        let picked = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |page, cx| {
            if let Some(answer) = platform::dialog_answer(picked.await) {
                let _ = page.update_in(cx, |page, _window, cx| {
                    page.export_at(space, format, answer, cx)
                });
            }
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
        match answer.map_err(|error| format!("Couldn't open the save dialog: {error}")) {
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
                    format!("Couldn't export \u{201c}{title}\u{201d}: {reason}"),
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
        let (document, tags) = {
            let library = self.library.read(cx);
            let Some(document) = library.document(space.id()).cloned() else {
                return self.finish(
                    format!(
                        "Couldn't export \u{201c}{}\u{201d}: its document isn't open",
                        display_title(&space)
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
            (document, tags)
        };
        if format == ExportFormat::CardsTsv
            && !document
                .iter()
                .any(|(b, _)| b.kind() == BlockKind::Card && b.has_text())
        {
            return self.finish(
                format!("No flashcards in \u{201c}{}\u{201d} to export.", display_title(&space)),
                cx,
            );
        }
        let Some(images) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            return self.finish("Couldn't export: no image folder is open".into(), cx);
        };
        let text_system = cx.text_system().clone();
        let title = display_title(&space).to_string();
        let started = Instant::now();
        let writing = write(document, tags, format, path.clone(), images, text_system, cx);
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
                    Ok(()) => format!("Exported to {}", path.display()),
                    Err(error) => format!("Couldn't export \u{201c}{title}\u{201d}: {error}"),
                };
                page.finish(line, cx);
            });
        })
        .detach();
    }

    fn refuse_while_exporting(&mut self, cx: &mut Context<Self>) -> bool {
        if self.exporting {
            self.say(
                "Couldn't export: another export is already running".into(),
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

    /// Exports flashcards across multiple notes (e.g. a `#tag` or Focus
    /// session review) as one Anki-compatible `.tsv` file.
    pub(super) fn start_export_multi_cards_tsv(
        &mut self,
        title: String,
        spaces: Vec<SpaceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answered = self.answered_export.take();
        if self.refuse_while_exporting(cx) {
            return;
        }
        if let Some(answer) = answered {
            match answer.map_err(|error| format!("Couldn't open the save dialog: {error}")) {
                Ok(path) => match export_path(path, "tsv") {
                    Ok(path) => self.export_multi_cards_at(title, spaces, path, cx),
                    Err(refusal) => self.say(refusal, cx),
                },
                Err(failed) => self.say(failed, cx),
            }
            return;
        }
        if replay::probing(cx) {
            eprintln!("replay: multi-note TSV export picker opens only interactively");
            return;
        }
        let directory = platform::documents_dir();
        let suggested = group_cards_tsv_file_name(&title);
        let picked = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |page, cx| {
            if let Some(answer) = platform::dialog_answer(picked.await) {
                let _ = page.update_in(cx, |page, _window, cx| {
                    match answer.map_err(|error| format!("Couldn't open the save dialog: {error}")) {
                        Ok(path) => match export_path(path, "tsv") {
                            Ok(path) => page.export_multi_cards_at(title, spaces, path, cx),
                            Err(refusal) => page.say(refusal, cx),
                        },
                        Err(failed) => page.say(failed, cx),
                    }
                });
            }
        })
        .detach();
    }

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
        let active_spaces: Vec<SpaceId> = {
            let library = self.library.read(cx);
            spaces
                .into_iter()
                .filter(|id| {
                    library.space(*id).is_some_and(|s| {
                        s.is_active() && s.layout() != focus_model::Layout::Pdf && library.may_open(*id)
                    })
                })
                .collect()
        };
        let missing: Vec<SpaceId> = {
            let library = self.library.read(cx);
            active_spaces
                .iter()
                .copied()
                .filter(|id| library.needs_document(*id))
                .collect()
        };
        if missing.is_empty() {
            return self.write_multi_cards_tsv(title, active_spaces, path, cx);
        }
        let store = self.store.clone();
        let library = self.library.clone();
        cx.spawn(async move |page, cx| {
            for id in missing {
                let load_task = cx.update(|cx| loads::load(&store, &library, id, cx));
                let _ = load_task.await;
            }
            let _ = page.update(cx, |page, cx| {
                page.write_multi_cards_tsv(title, active_spaces, path, cx);
            });
        })
        .detach();
    }

    fn write_multi_cards_tsv(
        &mut self,
        title: String,
        spaces: Vec<SpaceId>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let owned: Vec<(Block, Vec<String>)> = {
            let library = self.library.read(cx);
            let mut out = Vec::new();
            for space_id in spaces {
                let Some(space) = library
                    .space(space_id)
                    .filter(|s| s.is_active() && library.may_open(space_id))
                else {
                    continue;
                };
                let Some(doc) = library.document(space_id) else {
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
        if owned.is_empty() {
            return self.finish(format!("No flashcards in {title} to export."), cx);
        }
        let write_path = path.clone();
        let writing = cx.background_executor().spawn(async move {
            let refs: Vec<(&Block, Vec<String>)> =
                owned.iter().map(|(b, tags)| (b, tags.clone())).collect();
            let tsv = export_cards_tsv(&refs);
            focus_store::write_atomic(&write_path, tsv.as_bytes())
        });
        cx.spawn(async move |page, cx| {
            let result = writing.await;
            let _ = page.update(cx, |page, cx| {
                let line = match result {
                    Ok(()) => format!("Exported cards to {}", path.display()),
                    Err(error) => format!("Couldn't export cards: {error}"),
                };
                page.finish(line, cx);
            });
        })
        .detach();
    }

    /// Prompts for an Anki-compatible `.tsv` / `.txt` file and imports its
    /// flashcards into `target` (or into a new Note Page when `target` is
    /// `None`).
    pub(super) fn start_import_cards_tsv(
        &mut self,
        target: Option<SpaceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.importing {
            self.say("Another card import is already running.".into(), cx);
            return;
        }
        if replay::probing(cx) {
            eprintln!("replay: card TSV import picker opens only interactively");
            return;
        }
        self.importing = true;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import cards (TSV)".into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            let Some(path) = (match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            }) else {
                let _ = page.update(cx, |page, _| page.importing = false);
                return;
            };
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned());
            let read_path = path.clone();
            const MAX_TSV_BYTES: u64 = 16 * 1024 * 1024;
            let parsed = cx
                .background_executor()
                .spawn(async move {
                    let meta = std::fs::metadata(&read_path)?;
                    if meta.len() > MAX_TSV_BYTES {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "file is larger than 16 MB",
                        ));
                    }
                    let text = std::fs::read_to_string(&read_path)?;
                    Ok(parse_cards_tsv(&text))
                })
                .await;
            let _ = page.update_in(cx, |page, window, cx| {
                page.importing = false;
                match parsed {
                    Ok(cards) if cards.is_empty() => {
                        page.say("No flashcards found in that file.".into(), cx);
                    }
                    Ok(cards) => page.land_imported_cards(target, stem, cards, window, cx),
                    Err(error) => page.say(format!("Couldn't read {}: {error}", path.display()), cx),
                }
            });
        })
        .detach();
    }

    fn land_imported_cards(
        &mut self,
        target: Option<SpaceId>,
        file_stem: Option<String>,
        cards: Vec<(String, focus_model::Marks)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = crate::clock::Clock::now(cx);
        match target {
            None => {
                let imported = self.library.update(cx, |library, cx| {
                    let result = library.import_cards_as_new_note(file_stem.as_deref(), cards, now);
                    cx.notify();
                    result
                });
                match imported {
                    Some((_, count)) => {
                        let noun = if count == 1 { "card" } else { "cards" };
                        self.say(format!("Imported {count} {noun}."), cx);
                    }
                    None => self.say("No flashcards found in that file.".into(), cx),
                }
            }
            Some(space) => {
                if self.library.read(cx).needs_document(space) {
                    let loading = loads::load(&self.store, &self.library, space, cx);
                    cx.spawn_in(window, async move |page, cx| {
                        let loaded = loading.await;
                        let _ = page.update_in(cx, |page, window, cx| match loaded {
                            Ok(()) => page.land_imported_cards(Some(space), file_stem, cards, window, cx),
                            Err(reason) => page.say(format!("Couldn't import cards: {reason}"), cx),
                        });
                    })
                    .detach();
                    return;
                }
                let result = self.library.update(cx, |library, cx| {
                    let result = library.import_cards(space, cards, now);
                    cx.notify();
                    result
                });
                match result {
                    Ok(count) => {
                        let noun = if count == 1 { "card" } else { "cards" };
                        self.say(format!("Imported {count} {noun}."), cx);
                    }
                    Err(_) => self.say("Couldn't import cards into that note.".into(), cx),
                }
            }
        }
    }
}

/// Small visual swatch showing what each canvas export background looks like.
fn bg_swatch(bg: CanvasBackground, border: gpui::Hsla) -> AnyElement {
    match bg {
        CanvasBackground::Light => div()
            .flex_none()
            .size(px(18.))
            .rounded(px(4.))
            .border_1()
            .border_color(border)
            .bg(rgb(0xffffff))
            .flex()
            .items_center()
            .justify_center()
            .child(div().w(px(8.)).h(px(2.)).rounded(px(1.)).bg(rgb(0x1b1b1f)))
            .into_any_element(),
        CanvasBackground::Dark => div()
            .flex_none()
            .size(px(18.))
            .rounded(px(4.))
            .border_1()
            .border_color(border)
            .bg(rgb(0x28282d))
            .flex()
            .items_center()
            .justify_center()
            .child(div().w(px(8.)).h(px(2.)).rounded(px(1.)).bg(rgb(0xececf0)))
            .into_any_element(),
        CanvasBackground::Transparent => div()
            .flex_none()
            .size(px(18.))
            .rounded(px(4.))
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .child(div().flex_1().bg(rgb(0xd8d8df)))
                    .child(div().flex_1().bg(rgb(0xffffff))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .child(div().flex_1().bg(rgb(0xffffff)))
                    .child(div().flex_1().bg(rgb(0xd8d8df))),
            )
            .into_any_element(),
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
        "canvas" => focus_store::canvas_files_dir(&candidate).exists(),
        "md" => focus_store::files_dir(&candidate).exists(),
        _ => false,
    };
    if candidate.exists() || sibling_exists {
        let name = candidate
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "The file".into());
        return Err(format!(
            "{name} already exists, pick it in the dialog to replace it"
        ));
    }
    Ok(candidate)
}

/// Writes the requested format on the background executor using `focus-store`'s
/// atomic staging/write flow so failed exports never clobber existing files.
fn write(
    document: Document,
    tags: Vec<String>,
    format: ExportFormat,
    path: PathBuf,
    images: Arc<ImageStore>,
    text_system: Arc<TextSystem>,
    cx: &App,
) -> Task<io::Result<()>> {
    cx.background_executor().spawn(async move {
        match format {
            ExportFormat::JsonCanvas => focus_store::export_canvas(&path, &document, &images),
            ExportFormat::Markdown => {
                let text_system = WindowTextSystem::new(text_system);
                let drawings: Vec<focus_model::Drawing> =
                    drawings(&document, &text_system, |hash| images.read(hash).ok())
                        .into_iter()
                        .map(|drawing| focus_model::Drawing {
                            after: drawing.after,
                            png: drawing.png,
                        })
                        .collect();
                focus_store::export_markdown(&path, &document, drawings, &images)
            }
            ExportFormat::Svg(background) => {
                let text_system = WindowTextSystem::new(text_system);
                let svg = canvas_svg(&document, &text_system, background, |hash| {
                    images.read(hash).ok()
                });
                focus_store::write_atomic(&path, svg.as_bytes())
            }
            ExportFormat::Png(background) => {
                let text_system = WindowTextSystem::new(text_system);
                let png = canvas_png(&document, &text_system, background, |hash| {
                    images.read(hash).ok()
                })
                .map_err(io::Error::other)?;
                focus_store::write_atomic(&path, &png)
            }
            ExportFormat::CardsTsv => {
                let cards: Vec<(&Block, Vec<String>)> = document
                    .iter()
                    .map(|(block, _)| block)
                    .filter(|b| b.kind() == BlockKind::Card && b.has_text())
                    .map(|b| (b, tags.clone()))
                    .collect();
                let tsv = export_cards_tsv(&cards);
                focus_store::write_atomic(&path, tsv.as_bytes())
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_path_gets_extension_only_when_nothing_would_be_replaced() {
        let base = std::env::temp_dir().join(format!("focus-export-paths-{}", std::process::id()));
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
            Err("Plan.md already exists, pick it in the dialog to replace it".into())
        );

        std::fs::write(base.join("Sketch.svg"), b"<svg/>").unwrap();
        assert_eq!(
            export_path(base.join("Sketch"), "svg"),
            Err("Sketch.svg already exists, pick it in the dialog to replace it".into())
        );

        std::fs::create_dir_all(base.join("Board files")).unwrap();
        assert_eq!(
            export_path(base.join("Board"), "md"),
            Err("Board.md already exists, pick it in the dialog to replace it".into())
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
