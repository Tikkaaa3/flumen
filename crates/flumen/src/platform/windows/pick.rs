//! The system's open dialog with a list of file kinds, which GPUI's own
//! dialog can't show. It runs on a thread of its own, as GPUI's does, with
//! the window that asked as its owner, so the window waits while it is
//! open.

use std::path::{Path, PathBuf};

use gpui::{App, PathPromptOptions, Window};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING};

use super::desk::Hwnd;
use super::shared::FileKind;

/// GPUI's open dialog. It has no list of kinds, so it shows every file, not
/// only those with the extensions in `_only`.
pub fn prompt_for_paths(
    options: PathPromptOptions,
    _only: &[&'static str],
    _: &Window,
    cx: &App,
) -> impl Future<Output = Result<gpui::Result<Option<Vec<PathBuf>>>, impl Sized + use<>>> + use<> {
    cx.prompt_for_paths(options)
}

/// GPUI's save dialog, in `folder` and with `name` filled in.
pub fn prompt_for_new_path(
    folder: &Path,
    name: &str,
    _: &Window,
    cx: &App,
) -> impl Future<Output = Result<gpui::Result<Option<PathBuf>>, impl Sized + use<>>> + use<> {
    cx.prompt_for_new_path(folder, Some(name))
}

/// Shows the open dialog over `owner` with `kinds` in its list, the first
/// one picked, and many files allowed. It answers on the returned channel:
/// the files picked, none when it was closed, or why it couldn't open.
pub fn pick_files(
    owner: Option<Hwnd>,
    kinds: &'static [FileKind],
) -> async_channel::Receiver<Result<Vec<PathBuf>, String>> {
    let (send, answer) = async_channel::bounded(1);
    let owner = owner.map(|hwnd| hwnd.raw().0 as isize);
    let spawned = std::thread::Builder::new()
        .name("flumen-open-dialog".into())
        .spawn(move || {
            let owner = owner.map(|raw| HWND(raw as *mut _));
            let _ = send.send_blocking(show(owner, kinds));
        });
    if let Err(error) = spawned {
        let (send, failed) = async_channel::bounded(1);
        let _ = send.try_send(Err(error.to_string()));
        return failed;
    }
    answer
}

/// Shows the folder dialog over `owner`. It answers with the folder picked,
/// none when it was closed, or why it couldn't open.
pub fn pick_folder(
    owner: Option<Hwnd>,
) -> async_channel::Receiver<Result<Option<PathBuf>, String>> {
    let (send, answer) = async_channel::bounded(1);
    let owner = owner.map(|hwnd| hwnd.raw().0 as isize);
    let spawned = std::thread::Builder::new()
        .name("flumen-folder-dialog".into())
        .spawn(move || {
            let owner = owner.map(|raw| HWND(raw as *mut _));
            // SAFETY: as in `show`, COM is set up on this thread of our own
            // and torn down once the dialog has answered.
            let picked = unsafe {
                match CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok() {
                    Ok(()) => {
                        let picked = open_folder(owner);
                        CoUninitialize();
                        picked
                    }
                    Err(e) => Err(e.to_string()),
                }
            };
            let _ = send.send_blocking(picked);
        });
    if let Err(error) = spawned {
        let (send, failed) = async_channel::bounded(1);
        let _ = send.try_send(Err(error.to_string()));
        return failed;
    }
    answer
}

/// # Safety
/// COM must be set up on this thread.
unsafe fn open_folder(owner: Option<HWND>) -> Result<Option<PathBuf>, String> {
    let error = |e: windows::core::Error| e.to_string();
    // SAFETY: COM is set up on this thread, as the caller promises.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).map_err(error)?;
        dialog
            .SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .map_err(error)?;
        dialog
            .SetTitle(&HSTRING::from(crate::i18n::tr("Open a folder")))
            .map_err(error)?;
        if let Err(e) = dialog.Show(owner) {
            if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(e.to_string());
        }
        let item = dialog.GetResult().map_err(error)?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(error)?;
        let path = name.to_string().map_err(|e| e.to_string());
        windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const _));
        Ok(Some(PathBuf::from(path?)))
    }
}

fn show(owner: Option<HWND>, kinds: &[FileKind]) -> Result<Vec<PathBuf>, String> {
    // SAFETY: this thread is ours alone; COM is set up here and torn down
    // once the dialog has answered, and every interface it hands out is
    // dropped before that.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|e| e.to_string())?;
        let picked = open(owner, kinds);
        CoUninitialize();
        picked
    }
}

/// # Safety
/// COM must be set up on this thread.
unsafe fn open(owner: Option<HWND>, kinds: &[FileKind]) -> Result<Vec<PathBuf>, String> {
    let error = |e: windows::core::Error| e.to_string();
    // The specs point into these, which outlive the dialog.
    let names: Vec<HSTRING> = kinds
        .iter()
        .map(|(name, _)| HSTRING::from(crate::i18n::tr(name)))
        .collect();
    let patterns: Vec<HSTRING> = kinds.iter().map(|(_, spec)| HSTRING::from(*spec)).collect();
    let specs: Vec<COMDLG_FILTERSPEC> = names
        .iter()
        .zip(&patterns)
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: windows::core::PCWSTR(name.as_ptr()),
            pszSpec: windows::core::PCWSTR(spec.as_ptr()),
        })
        .collect();
    // SAFETY: COM is set up on this thread, as the caller promises, and the
    // specs' strings live until this returns.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).map_err(error)?;
        dialog
            .SetOptions(FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM)
            .map_err(error)?;
        if !specs.is_empty() {
            dialog.SetFileTypes(&specs).map_err(error)?;
            dialog.SetFileTypeIndex(1).map_err(error)?;
        }
        if let Err(e) = dialog.Show(owner) {
            if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(vec![]);
            }
            return Err(e.to_string());
        }
        let results = dialog.GetResults().map_err(error)?;
        let count = results.GetCount().map_err(error)?;
        let mut paths = Vec::with_capacity(count as usize);
        for ix in 0..count {
            let item = results.GetItemAt(ix).map_err(error)?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(error)?;
            let path = name.to_string().map_err(|e| e.to_string());
            windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as *const _));
            paths.push(PathBuf::from(path?));
        }
        Ok(paths)
    }
}
