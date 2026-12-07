//! File-system locations for the Files app: known folders, drives, free space, and icons for
//! any path (the same icons Explorer shows).
//!
//! Microsoft Learn: `SHGetKnownFolderPath`, `SHCreateItemFromParsingName`,
//! `IShellItemImageFactory::GetImage`, `GetLogicalDrives`, `GetVolumeInformationW`,
//! `GetDiskFreeSpaceExW`. Icon reads need a COM apartment.

use windows::Win32::Foundation::SIZE;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, GetDiskFreeSpaceExW, GetLogicalDrives,
    GetVolumeInformationW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Videos, IShellItemImageFactory, KF_FLAG_DEFAULT,
    SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES,
    SHGetFileInfoW, SHGetKnownFolderPath, SIIGBF_ICONONLY,
};
use windows::core::PCWSTR;

use crate::shell::Bgra;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    Profile,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

/// The path of a known folder (it may have been moved, for example into OneDrive).
pub fn known_folder(k: Known) -> Option<String> {
    let id = match k {
        Known::Profile => &FOLDERID_Profile,
        Known::Desktop => &FOLDERID_Desktop,
        Known::Documents => &FOLDERID_Documents,
        Known::Downloads => &FOLDERID_Downloads,
        Known::Pictures => &FOLDERID_Pictures,
        Known::Music => &FOLDERID_Music,
        Known::Videos => &FOLDERID_Videos,
    };
    // SAFETY: the returned string is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// "C:\".
    pub root: String,
    /// Volume label; empty when the volume has none or is not ready.
    pub label: String,
    pub free: Option<u64>,
    pub total: Option<u64>,
}

/// Mounted drive letters with their labels and space (`None` when not ready, for example an
/// empty card reader).
pub fn drives() -> Vec<Drive> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u32)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| {
            let root = format!("{}:\\", (b'A' + i as u8) as char);
            let w = crate::wide(&root);
            let mut label = [0u16; 261];
            // SAFETY: NUL-terminated root; the binding passes the label buffer length; the
            // other outputs are not requested.
            let ok = unsafe {
                GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, None)
            }
            .is_ok();
            let label = if ok {
                let n = label.iter().position(|&c| c == 0).unwrap_or(0);
                String::from_utf16_lossy(&label[..n])
            } else {
                String::new()
            };
            let (free, total) = free_space(&root).unzip();
            Drive {
                root,
                label,
                free,
                total,
            }
        })
        .collect()
}

/// (free bytes available to the user, total bytes) of the volume holding `path`.
pub fn free_space(path: &str) -> Option<(u64, u64)> {
    let w = crate::wide(path);
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: NUL-terminated path; out-pointers outlive the call.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut free), Some(&mut total), None) }
        .ok()?;
    Some((free, total))
}

/// The icon Explorer shows for `path` (file, folder or drive), `px` pixels square.
pub fn icon(path: &str, px: u32) -> Option<Bgra> {
    let w = crate::wide(path);
    // SAFETY: NUL-terminated path; interfaces are released on drop; the bitmap is deleted by
    // `bitmap_pixels`.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let hbm = factory
            .GetImage(
                SIZE {
                    cx: px as i32,
                    cy: px as i32,
                },
                SIIGBF_ICONONLY,
            )
            .ok()?;
        crate::shell::take_bitmap(hbm)
    }
}

/// The shell's type name for a file name or extension ("Text Document"), without touching the
/// disk (`SHGFI_USEFILEATTRIBUTES`).
pub fn type_name(name: &str, is_dir: bool) -> Option<String> {
    let w = crate::wide(name);
    let mut info = SHFILEINFOW::default();
    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    // SAFETY: NUL-terminated name; `info` and its size are passed together.
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            attrs,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if ok == 0 {
        return None;
    }
    let n = info.szTypeName.iter().position(|&c| c == 0).unwrap_or(0);
    let s = String::from_utf16_lossy(&info.szTypeName[..n]);
    (!s.is_empty()).then_some(s)
}

/// Moves items to the Recycle Bin (`IFileOperation` with `FOFX_RECYCLEONDELETE`, undoable).
/// Windows asks first if an item cannot be recycled and would be deleted permanently
/// (`FOF_WANTNUKEWARNING`). Returns `Ok(false)` when the user cancelled.
pub fn recycle(owner: crate::Win, paths: &[std::path::PathBuf]) -> crate::Result<bool> {
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    use windows::Win32::UI::Shell::{
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE,
        FileOperation, IFileOperation, IShellItem,
    };
    // SAFETY: COM is initialized on this thread; interfaces are released on drop; every path is
    // NUL-terminated and outlives its call. PerformOperations may show the shell's progress or
    // warning UI owned by `owner`.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE,
        )?;
        op.SetOwnerWindow(owner.hwnd().raw())?;
        for p in paths {
            let w = crate::wide(&p.to_string_lossy());
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None)?;
            op.DeleteItem(&item, None)?;
        }
        op.PerformOperations()?;
        Ok(!op.GetAnyOperationsAborted()?.as_bool())
    }
}

/// Opens the shell's Properties dialog for a file or folder (non-modal, owned by the shell).
pub fn properties(owner: crate::Win, path: &str) -> bool {
    use windows::Win32::UI::Shell::{SHOP_FILEPATH, SHObjectProperties};
    let w = crate::wide(path);
    // SAFETY: NUL-terminated path; no specific page.
    unsafe {
        SHObjectProperties(
            Some(owner.hwnd().raw()),
            SHOP_FILEPATH,
            PCWSTR(w.as_ptr()),
            PCWSTR::null(),
        )
    }
    .as_bool()
}

/// Watches one folder (not its subfolders) for added, removed, renamed or rewritten entries and
/// posts `msg` to a window on each change, from a worker thread blocked in
/// `WaitForMultipleObjects`. Stops and joins on drop. Changes may arrive in bursts; coalesce
/// them on the window side.
pub struct Watch {
    stop: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    pub fn start(dir: &std::path::Path, win: crate::Win, msg: u32) -> crate::Result<Self> {
        use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
        use windows::Win32::Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
            FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
            FindFirstChangeNotificationW, FindNextChangeNotification,
        };
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForMultipleObjects};

        let w = crate::wide(&dir.to_string_lossy());
        // SAFETY: NUL-terminated path; the handle is closed by the worker when it ends.
        let change = unsafe {
            FindFirstChangeNotificationW(
                PCWSTR(w.as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
            )?
        };
        // SAFETY: a manual-reset, initially clear event; closed in Drop after the worker ends.
        let stop = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
            Ok(h) => h,
            Err(e) => {
                // SAFETY: closes the notification handle created above.
                let _ = unsafe { FindCloseChangeNotification(change) };
                return Err(e);
            }
        };
        // Handles are plain kernel handles; the worker owns `change` and only waits on `stop`.
        let (c, s) = (change.0 as isize, stop.0 as isize);
        let spawned = std::thread::Builder::new()
            .name("folder-watch".into())
            .spawn(move || {
                let change = HANDLE(c as *mut core::ffi::c_void);
                let stop = HANDLE(s as *mut core::ffi::c_void);
                loop {
                    // SAFETY: both handles stay valid until this loop ends (Drop joins before
                    // closing `stop`; `change` is closed below).
                    let r = unsafe { WaitForMultipleObjects(&[change, stop], false, INFINITE) };
                    if r != WAIT_OBJECT_0 {
                        break; // stop signalled, or an error
                    }
                    win.post(msg, 0, 0);
                    // SAFETY: re-arms the notification handle owned by this thread.
                    if unsafe { FindNextChangeNotification(change) }.is_err() {
                        break;
                    }
                }
                // SAFETY: closes the notification handle owned by this thread.
                let _ = unsafe { FindCloseChangeNotification(change) };
            });
        match spawned {
            Ok(t) => Ok(Self {
                stop: s,
                thread: Some(t),
            }),
            Err(_) => {
                // SAFETY: the worker never started; close both handles here.
                unsafe {
                    let _ = FindCloseChangeNotification(change);
                    let _ = CloseHandle(stop);
                }
                Err(crate::Error::from_thread())
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Threading::SetEvent;
        let stop = HANDLE(self.stop as *mut core::ffi::c_void);
        // SAFETY: `stop` is the event created in `start`; it is closed only after the worker
        // has been joined.
        unsafe {
            let _ = SetEvent(stop);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // SAFETY: as above.
        let _ = unsafe { CloseHandle(stop) };
    }
}

/// A thumbnail of `path` fitting in `px` x `px` (photos, videos, documents with previews), or
/// its icon when there is no thumbnail. Can take a while the first time (the shell generates
/// and caches thumbnails): call it from a worker thread with its own COM apartment.
pub fn thumbnail(path: &str, px: u32) -> Option<Bgra> {
    use windows::Win32::UI::Shell::SIIGBF_RESIZETOFIT;
    let w = crate::wide(path);
    // SAFETY: NUL-terminated path; interfaces are released on drop; the bitmap is deleted by
    // `take_bitmap`.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let hbm = factory
            .GetImage(
                SIZE {
                    cx: px as i32,
                    cy: px as i32,
                },
                SIIGBF_RESIZETOFIT,
            )
            .ok()?;
        crate::shell::take_bitmap(hbm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_folders_and_system_drive_exist() {
        let _com = crate::com::init_sta().unwrap();
        let docs = known_folder(Known::Documents).unwrap();
        assert!(std::path::Path::new(&docs).is_dir());
        let d = drives();
        assert!(d.iter().any(|d| d.root == "C:\\" && d.total.is_some()));
        assert!(icon("C:\\", 32).is_some());
        assert!(type_name("a.txt", false).is_some());
    }
}
