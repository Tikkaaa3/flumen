//! The system's save dialog with a note's export formats in its "Save as
//! type" list, and for the picture formats a **Background** dropdown of its
//! own, through `IFileDialogCustomize`, which GPUI's dialog can't show. It
//! runs on a thread of its own, as the open dialog does.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    CDCS_ENABLEDVISIBLE, CDCS_INACTIVE, FDE_OVERWRITE_RESPONSE, FDE_SHAREVIOLATION_RESPONSE,
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileSaveDialog, IFileDialog,
    IFileDialogCustomize, IFileDialogEvents, IFileDialogEvents_Impl, IFileSaveDialog, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, Interface, PCWSTR, Ref, implement};

use super::desk::Hwnd;

/// One entry of the "Save as type" list: its name, its pattern, its
/// extension without the dot, and whether the **Background** dropdown
/// shows for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SaveKind {
    pub name: &'static str,
    pub pattern: &'static str,
    pub extension: &'static str,
    pub backdrop: bool,
}

/// What the save dialog asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SaveAsk {
    pub title: &'static str,
    pub folder: PathBuf,
    /// The name it starts with, without an extension.
    pub name: String,
    pub kinds: Vec<SaveKind>,
    /// The **Background** dropdown's items, already in the language in
    /// use, the first picked at the start.
    pub backdrops: Vec<&'static str>,
}

/// What the save dialog answered: the path, which kind was picked, and the
/// **Background** item picked, as indexes from 0.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Saved {
    pub path: PathBuf,
    pub kind: usize,
    pub backdrop: usize,
}

/// The dropdown's group and the dropdown, as the dialog names its controls.
const GROUP: u32 = 1;
const COMBO: u32 = 2;

/// Shows the save dialog over `owner`. It answers on the returned channel:
/// what was picked, none when it was closed, or why it couldn't open.
pub fn save_file(
    owner: Option<Hwnd>,
    ask: SaveAsk,
) -> async_channel::Receiver<Result<Option<Saved>, String>> {
    let (send, answer) = async_channel::bounded(1);
    let owner = owner.map(|hwnd| hwnd.raw().0 as isize);
    let spawned = std::thread::Builder::new()
        .name("flumen-save-dialog".into())
        .spawn(move || {
            let owner = owner.map(|raw| HWND(raw as *mut _));
            // SAFETY: this thread is ours alone; COM is set up here and torn
            // down once the dialog has answered, and every interface it hands
            // out is dropped before that.
            let saved = unsafe {
                match CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok() {
                    Ok(()) => {
                        let saved = show(owner, &ask);
                        CoUninitialize();
                        saved
                    }
                    Err(e) => Err(e.to_string()),
                }
            };
            let _ = send.send_blocking(saved);
        });
    if let Err(error) = spawned {
        let (send, failed) = async_channel::bounded(1);
        let _ = send.try_send(Err(error.to_string()));
        return failed;
    }
    answer
}

/// Shows or hides the **Background** dropdown as the kind picked changes.
#[implement(IFileDialogEvents)]
struct TypeWatch {
    backdrop: Vec<bool>,
}

impl TypeWatch {
    /// Shows the dropdown when the kind at `index`, counted from 1 as the
    /// dialog counts, takes a background.
    fn show_for(&self, dialog: &IFileDialog, index: u32) -> windows::core::Result<()> {
        let wants = index
            .checked_sub(1)
            .and_then(|ix| self.backdrop.get(ix as usize))
            .copied()
            .unwrap_or(false);
        let customize: IFileDialogCustomize = dialog.cast()?;
        let state = if wants {
            CDCS_ENABLEDVISIBLE
        } else {
            CDCS_INACTIVE
        };
        // A group's state hides only its label, so the dropdown has its own.
        // SAFETY: the dialog is alive while it calls us.
        unsafe {
            customize.SetControlState(GROUP, state)?;
            customize.SetControlState(COMBO, state)
        }
    }
}

impl IFileDialogEvents_Impl for TypeWatch_Impl {
    fn OnFileOk(&self, _: Ref<IFileDialog>) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnFolderChanging(
        &self,
        _: Ref<IFileDialog>,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnFolderChange(&self, _: Ref<IFileDialog>) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnSelectionChange(&self, _: Ref<IFileDialog>) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnShareViolation(
        &self,
        _: Ref<IFileDialog>,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<FDE_SHAREVIOLATION_RESPONSE> {
        Ok(FDE_SHAREVIOLATION_RESPONSE(0))
    }

    fn OnTypeChange(&self, pfd: Ref<IFileDialog>) -> windows::core::Result<()> {
        let Some(dialog) = pfd.as_ref() else {
            return Ok(());
        };
        // SAFETY: the dialog is alive while it calls us.
        let index = unsafe { dialog.GetFileTypeIndex()? };
        self.show_for(dialog, index)
    }

    fn OnOverwrite(
        &self,
        _: Ref<IFileDialog>,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<FDE_OVERWRITE_RESPONSE> {
        Ok(FDE_OVERWRITE_RESPONSE(0))
    }
}

/// # Safety
/// COM must be set up on this thread.
unsafe fn show(owner: Option<HWND>, ask: &SaveAsk) -> Result<Option<Saved>, String> {
    let error = |e: windows::core::Error| e.to_string();
    // The specs point into these, which outlive the dialog.
    let names: Vec<HSTRING> = ask
        .kinds
        .iter()
        .map(|k| HSTRING::from(crate::i18n::tr(k.name)))
        .collect();
    let patterns: Vec<HSTRING> = ask.kinds.iter().map(|k| HSTRING::from(k.pattern)).collect();
    let specs: Vec<COMDLG_FILTERSPEC> = names
        .iter()
        .zip(&patterns)
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    let has_backdrop = ask.kinds.iter().any(|k| k.backdrop) && !ask.backdrops.is_empty();
    // SAFETY: COM is set up on this thread, as the caller promises, and the
    // specs' strings live until this returns.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).map_err(error)?;
        dialog
            .SetOptions(FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM)
            .map_err(error)?;
        dialog
            .SetTitle(&HSTRING::from(crate::i18n::tr(ask.title)))
            .map_err(error)?;
        if !specs.is_empty() {
            dialog.SetFileTypes(&specs).map_err(error)?;
            dialog.SetFileTypeIndex(1).map_err(error)?;
            // With a default extension set, the dialog adds the extension of
            // the kind picked, and changes it when the kind changes.
            let first = HSTRING::from(ask.kinds[0].extension);
            dialog.SetDefaultExtension(&first).map_err(error)?;
        }
        dialog
            .SetFileName(&HSTRING::from(ask.name.as_str()))
            .map_err(error)?;
        if let Some(folder) = shell_item(&ask.folder) {
            let _ = dialog.SetFolder(&folder);
        }
        let mut cookie = None;
        if has_backdrop {
            let customize: IFileDialogCustomize = dialog.cast().map_err(error)?;
            customize
                .StartVisualGroup(GROUP, &HSTRING::from(crate::i18n::tr("Background")))
                .map_err(error)?;
            customize.AddComboBox(COMBO).map_err(error)?;
            for (ix, label) in ask.backdrops.iter().enumerate() {
                customize
                    .AddControlItem(COMBO, ix as u32, &HSTRING::from(*label))
                    .map_err(error)?;
            }
            customize.SetSelectedControlItem(COMBO, 0).map_err(error)?;
            customize.EndVisualGroup().map_err(error)?;
            let watch = TypeWatch {
                backdrop: ask.kinds.iter().map(|k| k.backdrop).collect(),
            };
            let as_dialog: IFileDialog = dialog.cast().map_err(error)?;
            watch.show_for(&as_dialog, 1).map_err(error)?;
            let events: IFileDialogEvents = watch.into();
            cookie = Some(dialog.Advise(&events).map_err(error)?);
        }
        let shown = dialog.Show(owner);
        let picked = match shown {
            Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(None),
            Err(e) => Err(e.to_string()),
            Ok(()) => (|| {
                let item = dialog.GetResult().map_err(error)?;
                let name = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(error)?;
                let path = name.to_string().map_err(|e| e.to_string());
                CoTaskMemFree(Some(name.0 as *const _));
                let kind = dialog.GetFileTypeIndex().map_err(error)?.saturating_sub(1) as usize;
                let backdrop = match has_backdrop {
                    true => {
                        let customize: IFileDialogCustomize = dialog.cast().map_err(error)?;
                        customize.GetSelectedControlItem(COMBO).unwrap_or(0) as usize
                    }
                    false => 0,
                };
                Ok(Some(Saved {
                    path: PathBuf::from(path?),
                    kind,
                    backdrop,
                }))
            })(),
        };
        if let Some(cookie) = cookie {
            let _ = dialog.Unadvise(cookie);
        }
        picked
    }
}

/// The shell's item for a folder on disk, for the dialog to start in.
fn shell_item(folder: &Path) -> Option<IShellItem> {
    let path = HSTRING::from(folder.as_os_str());
    // SAFETY: the path string lives across the call.
    unsafe { SHCreateItemFromParsingName(&path, None).ok() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens the real save dialog with a note space's formats, for a person
    /// or a UI Automation script to look at and close:
    /// `cargo test -p flumen --bins save_dialog_opens -- --ignored --nocapture`.
    #[test]
    #[ignore = "opens a window and waits for it to close"]
    fn save_dialog_opens() {
        let kind = |name, pattern, extension, backdrop| SaveKind {
            name,
            pattern,
            extension,
            backdrop,
        };
        let ask = SaveAsk {
            title: "Export",
            folder: std::env::temp_dir(),
            name: "Board".into(),
            kinds: vec![
                kind("PNG image", "*.png", "png", true),
                kind("SVG image", "*.svg", "svg", true),
                kind("JSON Canvas", "*.canvas", "canvas", false),
                kind("Markdown", "*.md", "md", false),
            ],
            backdrops: vec!["Light", "Dark", "Transparent"],
        };
        let answer = save_file(None, ask).recv_blocking();
        println!("save-dialog answer={answer:?}");
    }

    /// The same, starting on a kind with no background, so the Background
    /// dropdown starts hidden: `save_dialog_hides_background`.
    #[test]
    #[ignore = "opens a window and waits for it to close"]
    fn save_dialog_hides_background() {
        let kind = |name, pattern, extension, backdrop| SaveKind {
            name,
            pattern,
            extension,
            backdrop,
        };
        let ask = SaveAsk {
            title: "Export",
            folder: std::env::temp_dir(),
            name: "Plan".into(),
            kinds: vec![
                kind("Markdown", "*.md", "md", false),
                kind("PNG image", "*.png", "png", true),
            ],
            backdrops: vec!["Light", "Dark", "Transparent"],
        };
        let answer = save_file(None, ask).recv_blocking();
        println!("save-dialog answer={answer:?}");
    }
}
