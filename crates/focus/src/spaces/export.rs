//! Exporting a Space from its row's menu, as Markdown or, for a note space,
//! as a JSON Canvas file. The save picker picks the path, the document loads if it isn't in memory, and the ink is
//! rasterized and the file written on the background executor. The line under
//! the filter row says where the file went, or why it didn't.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use focus_model::{Document, Space, SpaceId};
use focus_store::ImageStore;
use gpui::{App, Context, Task, TextSystem, Window, WindowTextSystem};

use super::{Notice, SpacesPage, display_title};
use crate::editor::drawings;
use crate::images::Images;
use crate::loads;
use crate::platform::{self, PathAnswer};
use crate::replay;
use crate::report;

impl SpacesPage {
    /// Takes what a replayed `export` step answers, as the save picker
    /// would have.
    pub fn answer_export(&mut self, answer: PathAnswer) {
        self.answered_export = Some(answer);
    }

    /// Opens the save picker for `space`, or exports to the path a replay
    /// answered with.
    pub(super) fn start_export(
        &mut self,
        space: SpaceId,
        canvas: bool,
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
            return self.export_at(space, canvas, answer, cx);
        }
        if replay::probing(cx) {
            // A dialog would wait for a person the replay doesn't have.
            eprintln!("replay: the export picker opens only for an export step");
            return;
        }
        let directory = platform::documents_dir();
        let suggested = match canvas {
            true => focus_model::canvas_file_name(&space),
            false => focus_model::file_name(&space),
        };
        let picked = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |page, cx| {
            if let Some(answer) = platform::dialog_answer(picked.await) {
                let _ = page.update_in(cx, |page, _window, cx| {
                    page.export_at(space, canvas, answer, cx)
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
        canvas: bool,
        answer: PathAnswer,
        cx: &mut Context<Self>,
    ) {
        let extension = if canvas { "canvas" } else { "md" };
        match answer.map_err(|error| format!("Couldn't open the save dialog: {error}")) {
            Ok(path) => match export_path(path, extension) {
                Ok(path) => self.export_space(space, canvas, path, cx),
                Err(refusal) => self.say(refusal, cx),
            },
            Err(failed) => self.say(failed, cx),
        }
    }

    /// Exports after `space`'s document loads, when it isn't in memory.
    fn export_space(&mut self, space: Space, canvas: bool, path: PathBuf, cx: &mut Context<Self>) {
        if self.refuse_while_exporting(cx) {
            return;
        }
        self.exporting = true;
        if self.library.read(cx).document(space.id()).is_some() {
            return self.export_loaded(space, canvas, path, cx);
        }
        let loading = loads::load(&self.store, &self.library, space.id(), cx);
        let title = display_title(&space).to_string();
        cx.spawn(async move |page, cx| {
            let loaded = loading.await;
            let _ = page.update(cx, |page, cx| match loaded {
                Ok(()) => page.export_loaded(space, canvas, path, cx),
                Err(reason) => page.finish(
                    format!("Couldn't export \u{201c}{title}\u{201d}: {reason}"),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn export_loaded(&mut self, space: Space, canvas: bool, path: PathBuf, cx: &mut Context<Self>) {
        let Some(document) = self.library.read(cx).document(space.id()).cloned() else {
            return self.finish(
                format!(
                    "Couldn't export \u{201c}{}\u{201d}: its document isn't open",
                    display_title(&space)
                ),
                cx,
            );
        };
        let Some(images) = cx.try_global::<Images>().map(|images| images.0.clone()) else {
            return self.finish("Couldn't export: no image folder is open".into(), cx);
        };
        let text_system = cx.text_system().clone();
        let title = display_title(&space).to_string();
        let started = Instant::now();
        let writing = write(document, canvas, path.clone(), images, text_system, cx);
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
    let files = match extension {
        "canvas" => focus_store::canvas_files_dir(&candidate),
        _ => focus_store::files_dir(&candidate),
    };
    if candidate.exists() || files.exists() {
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

/// Writes the format the menu asked for, whatever the picked file is called:
/// a JSON Canvas file, or the Markdown and its assets with `document`'s ink
/// rasterized, all on the background executor.
fn write(
    document: Document,
    canvas: bool,
    path: PathBuf,
    images: Arc<ImageStore>,
    text_system: Arc<TextSystem>,
    cx: &App,
) -> Task<io::Result<()>> {
    cx.background_executor().spawn(async move {
        if canvas {
            return focus_store::export_canvas(&path, &document, &images);
        }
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_path_gets_md_only_when_nothing_would_be_replaced() {
        let base = std::env::temp_dir().join(format!("focus-export-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        assert_eq!(
            export_path(base.join("Plan"), "md"),
            Ok(base.join("Plan.md"))
        );

        std::fs::write(base.join("Plan.md"), b"keep me").unwrap();
        assert_eq!(
            export_path(base.join("Plan"), "md"),
            Err("Plan.md already exists, pick it in the dialog to replace it".into())
        );

        std::fs::create_dir_all(base.join("Board files")).unwrap();
        assert_eq!(
            export_path(base.join("Board"), "md"),
            Err("Board.md already exists, pick it in the dialog to replace it".into())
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
