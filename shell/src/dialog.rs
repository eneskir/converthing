//! The windows of the file explorer: choosing files, choosing a folder, and showing where a file is.
//! Each call runs on a thread of its own, since they wait and need COM in a mode of their own.

use std::path::{Path, PathBuf};
use std::{io, thread};

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_RECYCLEONDELETE,
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, FileOperation,
    IFileOpenDialog, IFileOperation, ILCreateFromPathW, ILFree, IShellItem, SHCreateItemFromParsingName,
    SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, Result};

/// The files somebody chose; none when they closed the window. `owner` is the handle of the window it belongs to.
pub fn files(owner: isize) -> io::Result<Vec<PathBuf>> {
    apart(move || choose(owner, FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST))
}

pub fn folder(owner: isize) -> io::Result<Option<PathBuf>> {
    apart(move || choose(owner, FOS_PICKFOLDERS)).map(|chosen| chosen.into_iter().next())
}

/// The language of the menus of Windows, English when it is none that the window speaks.
pub fn language() -> &'static str {
    const LANGUAGE_ALONE: u16 = 0x3ff;
    // SAFETY: it takes nothing and only tells a number.
    match unsafe { GetUserDefaultUILanguage() } & LANGUAGE_ALONE {
        0x04 => "zh",
        0x07 => "de",
        0x0a => "es",
        0x0c => "fr",
        0x16 => "pt",
        0x1f => "tr",
        _ => "en",
    }
}

/// Opens the folder of the first file with all files of that folder marked.
pub fn reveal(files: &[PathBuf]) -> io::Result<()> {
    let Some(folder) = files.first().and_then(|file| file.parent()).map(Path::to_owned) else { return Ok(()) };
    let files: Vec<_> = files.iter().filter(|file| file.parent() == Some(&folder)).cloned().collect();
    apart(move || {
        let lists: Vec<_> = std::iter::once(&folder).chain(&files).map(|path| HSTRING::from(path.as_path())).collect();
        // SAFETY: every list is made here from a text that ends with a zero and is given back once, after its use.
        unsafe {
            let lists: Vec<_> = lists.iter().map(|path| ILCreateFromPathW(path)).collect();
            let marked: Vec<_> = lists[1..].iter().map(|list| list.cast_const()).filter(|list| !list.is_null()).collect();
            let shown = if lists[0].is_null() {
                Err(windows::core::Error::from_thread())
            } else {
                SHOpenFolderAndSelectItems(lists[0], Some(&marked), 0)
            };
            lists.iter().for_each(|&list| ILFree(Some(list.cast_const())));
            shown
        }
    })
}

/// Moves a file to the Recycle Bin, without a word.
pub fn recycle(file: &Path) -> io::Result<()> {
    let name = HSTRING::from(file);
    apart(move || {
        // SAFETY: `apart` began COM on this thread, and the name ends with a zero.
        unsafe {
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            operation
                .SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_RECYCLEONDELETE)?;
            let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
            operation.DeleteItem(&item, None)?;
            operation.PerformOperations()
        }
    })?;
    if file.exists() { Err(io::ErrorKind::ResourceBusy.into()) } else { Ok(()) }
}

fn apart<T: Send + 'static>(act: impl FnOnce() -> Result<T> + Send + 'static) -> io::Result<T> {
    let done = thread::Builder::new().spawn(move || {
        // SAFETY: COM begins and ends on this thread, which nothing else uses, and everything `act` got from it is gone by then.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let done = act();
            CoUninitialize();
            done
        }
    })?;
    done.join().map_err(|_| io::Error::other("the window of the explorer failed"))?.map_err(io::Error::from)
}

fn choose(owner: isize, options: FILEOPENDIALOGOPTIONS) -> Result<Vec<PathBuf>> {
    // SAFETY: `apart` began COM on this thread; the texts Windows gives are copied before they are given back.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | options | FOS_FORCEFILESYSTEM)?;
        if let Err(error) = dialog.Show(Some(HWND(owner as *mut _))) {
            return if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) { Ok(Vec::new()) } else { Err(error) };
        }
        let chosen = dialog.GetResults()?;
        (0..chosen.GetCount()?)
            .map(|place| {
                let name = chosen.GetItemAt(place)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = PathBuf::from(HSTRING::from_wide(name.as_wide()).to_os_string());
                CoTaskMemFree(Some(name.0.cast_const().cast()));
                Ok(path)
            })
            .collect()
    }
}
