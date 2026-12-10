//! Choosing files to open and where to save: in a window of CrowShell's Files
//! ([`crate::filesapp`]), or in Windows' own dialogs when Files is not there. Both block: call
//! them on a worker thread with a COM apartment ([`crate::com::init_sta`]).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileopendialog>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifilesavedialog>

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
    FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{Interface, PCWSTR};

use crate::Hwnd;
use crate::filesapp::{self, Pick, Picker};

/// Kinds of files to choose from: what it is called, and patterns such as `*.png;*.jpg`.
pub type Kinds<'a> = &'a [(&'a str, &'a str)];

fn path_of(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: a live item; the string is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s.map(PathBuf::from)
    }
}

/// What both dialogs have in common.
fn prepare(d: &IFileDialog, kinds: Kinds<'_>, folder: Option<&Path>) -> crate::Result<()> {
    let names: Vec<(Vec<u16>, Vec<u16>)> = kinds
        .iter()
        .map(|(n, p)| (crate::wide(n), crate::wide(p)))
        .collect();
    let specs: Vec<COMDLG_FILTERSPEC> = names
        .iter()
        .map(|(n, p)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(n.as_ptr()),
            pszSpec: PCWSTR(p.as_ptr()),
        })
        .collect();
    // SAFETY: a live dialog; the filter strings and the path outlive the calls, which copy.
    unsafe {
        if !specs.is_empty() {
            d.SetFileTypes(&specs)?;
        }
        if let Some(f) = folder {
            let w = crate::wide(&f.to_string_lossy());
            let item: crate::Result<IShellItem> =
                SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None);
            if let Ok(item) = item {
                let _ = d.SetFolder(&item);
            }
        }
    }
    Ok(())
}

fn open_dialog(
    owner: Option<Hwnd>,
    kinds: Kinds<'_>,
    folder: Option<&Path>,
    several: bool,
) -> crate::Result<Vec<PathBuf>> {
    // SAFETY: COM is initialized on this thread; interfaces are released on drop.
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut o = d.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST;
        if several {
            o |= FOS_ALLOWMULTISELECT;
        }
        d.SetOptions(o)?;
        prepare(&d.cast()?, kinds, folder)?;
        d.Show(owner.map(|h| h.raw()))?;
        let items = d.GetResults()?;
        let n = items.GetCount()?;
        Ok((0..n)
            .filter_map(|i| path_of(&items.GetItemAt(i).ok()?))
            .collect())
    }
}

fn in_files(
    what: Pick,
    kinds: Kinds<'_>,
    folder: Option<&Path>,
    name: &str,
) -> std::io::Result<Vec<PathBuf>> {
    let filters = kinds
        .iter()
        .map(|(n, p)| (n.to_string(), p.to_string()))
        .collect();
    filesapp::pick(&Picker {
        what,
        start: folder.map(Path::to_path_buf),
        filters,
        name: name.to_string(),
        ..Default::default()
    })
}

/// Files to open; none when the user did not choose.
pub fn open(
    owner: Option<Hwnd>,
    kinds: Kinds<'_>,
    folder: Option<&Path>,
    several: bool,
) -> Vec<PathBuf> {
    let what = if several { Pick::Files } else { Pick::File };
    in_files(what, kinds, folder, "")
        .or_else(|_| open_dialog(owner, kinds, folder, several))
        .unwrap_or_default()
}

/// Where to save, suggesting `name`; `ext` (without the dot) is added to names without one.
pub fn save(
    owner: Option<Hwnd>,
    kinds: Kinds<'_>,
    folder: Option<&Path>,
    name: &str,
    ext: &str,
) -> Option<PathBuf> {
    if let Ok(v) = in_files(Pick::Save, kinds, folder, name) {
        let mut p = v.into_iter().next()?;
        if p.extension().is_none() && !ext.is_empty() {
            p.set_extension(ext);
        }
        return Some(p);
    }
    let (name, ext) = (crate::wide(name), crate::wide(ext));
    // SAFETY: as above; the strings outlive the calls.
    unsafe {
        let d: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)
            .ok()?;
        prepare(&d.cast().ok()?, kinds, folder).ok()?;
        d.SetFileName(PCWSTR(name.as_ptr())).ok()?;
        if ext.len() > 1 {
            d.SetDefaultExtension(PCWSTR(ext.as_ptr())).ok()?;
        }
        d.Show(owner.map(|h| h.raw())).ok()?;
        path_of(&d.GetResult().ok()?)
    }
}
