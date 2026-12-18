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
    FOLDERID_CommonStartup, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads,
    FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_ProgramFiles, FOLDERID_Startup,
    FOLDERID_Videos, IShellItemImageFactory, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
    SHFILEINFOW, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SHGetKnownFolderPath,
    SIIGBF_ICONONLY,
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
    /// Programs started at sign-in for this user.
    Startup,
    /// Programs started at sign-in for every user.
    CommonStartup,
    /// Shortcuts to the files and folders this user opened lately.
    Recent,
    /// The Start menu's programs: this user's, and everyone's.
    Programs,
    CommonPrograms,
    /// The Start menu itself, around its Programs folder: some installers put their shortcuts
    /// beside that folder, and Windows' Start lists them as well.
    /// <https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid>
    StartMenu,
    CommonStartMenu,
    /// What is on everyone's desktop.
    PublicDesktop,
    /// Where programs are that only an administrator may put there.
    ProgramFiles,
}

fn folder_id(k: Known) -> &'static windows::core::GUID {
    match k {
        Known::Profile => &FOLDERID_Profile,
        Known::ProgramFiles => &FOLDERID_ProgramFiles,
        Known::Desktop => &FOLDERID_Desktop,
        Known::Documents => &FOLDERID_Documents,
        Known::Downloads => &FOLDERID_Downloads,
        Known::Pictures => &FOLDERID_Pictures,
        Known::Music => &FOLDERID_Music,
        Known::Videos => &FOLDERID_Videos,
        Known::Startup => &FOLDERID_Startup,
        Known::CommonStartup => &FOLDERID_CommonStartup,
        Known::Recent => &windows::Win32::UI::Shell::FOLDERID_Recent,
        Known::Programs => &windows::Win32::UI::Shell::FOLDERID_Programs,
        Known::CommonPrograms => &windows::Win32::UI::Shell::FOLDERID_CommonPrograms,
        Known::PublicDesktop => &windows::Win32::UI::Shell::FOLDERID_PublicDesktop,
        Known::StartMenu => &windows::Win32::UI::Shell::FOLDERID_StartMenu,
        Known::CommonStartMenu => &windows::Win32::UI::Shell::FOLDERID_CommonStartMenu,
    }
}

/// Makes another folder this user's Documents, Pictures and so on. The files in the old one
/// stay where they are.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shsetknownfolderpath>
pub fn set_known_folder(k: Known, path: &str) -> crate::Result<()> {
    use windows::Win32::UI::Shell::SHSetKnownFolderPath;
    let w = crate::wide(path);
    // SAFETY: a known id and a NUL-terminated path; no token is this user.
    unsafe { SHSetKnownFolderPath(folder_id(k), 0, None, PCWSTR(w.as_ptr())) }
}

/// The path of a known folder (it may have been moved, for example into OneDrive).
pub fn known_folder(k: Known) -> Option<String> {
    let id = folder_id(k);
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
/// empty card reader). One of another PC that doesn't answer keeps whoever asks waiting:
/// worker threads only; elsewhere [`drives_here`].
pub fn drives() -> Vec<Drive> {
    drives_that(|_| true)
}

/// As [`drives`], without those of other PCs.
/// <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdrivetypew>
pub fn drives_here() -> Vec<Drive> {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::WindowsProgramming::DRIVE_REMOTE;
    drives_that(|root| {
        let w = crate::wide(root);
        // SAFETY: NUL-terminated root that outlives the call.
        unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) != DRIVE_REMOTE }
    })
}

fn drives_that(wanted: impl Fn(&str) -> bool) -> Vec<Drive> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u32)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i as u8) as char))
        .filter(|root| wanted(root))
        .map(|root| {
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

/// How many drive letters there are. Unlike [`drives`], never waits for a drive.
pub fn drive_letters() -> usize {
    // SAFETY: no arguments.
    unsafe { GetLogicalDrives() }.count_ones() as usize
}

/// Whether a path is on a drive of this PC's own (not a network or removable one, which may
/// keep whoever asks waiting).
/// <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdrivetypew>
pub fn is_on_fixed_drive(path: &str) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_RAMDISK: u32 = 6;
    let b = path.as_bytes();
    if b.len() < 3 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
        return false;
    }
    let root = crate::wide(&format!("{}:\\", b[0] as char));
    // SAFETY: NUL-terminated root that outlives the call.
    let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    matches!(kind, DRIVE_FIXED | DRIVE_RAMDISK)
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
        crate::shell::without_frame(crate::shell::take_bitmap(hbm)?, |px| icon(path, px))
    }
}

/// Tells the shell, and the programs that show `path`, that it changed (a folder's icon, for
/// one): its caches of icons are read again. Returns at once.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shchangenotify>
pub fn tell_changed(path: &str) {
    use windows::Win32::UI::Shell::{SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify};
    let w = crate::wide(path);
    // SAFETY: a NUL-terminated path that outlives the call; without SHCNF_FLUSH the event is
    // only queued.
    unsafe { SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(w.as_ptr().cast()), None) };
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

/// Where a shortcut (.lnk) points, as stored in it (`SLGP_RAWPATH`: environment variables
/// expanded, nothing resolved or touched on disk, so a missing or network target never
/// blocks). `None` for shortcuts to things that are not files (an app, a shell folder).
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishelllinkw-getpath>
pub fn link_target(lnk: &std::path::Path) -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
    use windows::core::Interface;
    let w = crate::wide(&lnk.to_string_lossy());
    let mut buf = [0u16; 1024];
    // SAFETY: COM is initialized on this thread; the path is NUL-terminated; the buffer's
    // length is passed with it; no find data is requested; interfaces are released on drop.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        link.GetPath(&mut buf, core::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    // It may be written with variables in there: "%windir%\regedit.exe".
    let path = crate::startup::expand_env(&String::from_utf16_lossy(&buf[..n]));
    (!path.is_empty()).then(|| std::path::PathBuf::from(path))
}

/// Lets the user choose a folder, in a window of CrowShell's Files ([`crate::filesapp::pick`]
/// can do more), or where that is missing, in Windows' own. Blocks, and may run a message loop
/// of its own: call it on a worker thread with a COM apartment. `None` when nothing was chosen.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileopendialog>
pub fn pick_folder(title: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    let ours = crate::filesapp::Picker {
        title: title.into(),
        ..Default::default()
    };
    if let Ok(chosen) = crate::filesapp::pick(&ours) {
        let first = chosen.into_iter().next();
        return first.map(|p| p.to_string_lossy().into_owned());
    }
    let title = crate::wide(title);
    // SAFETY: COM is initialized on this thread; the title is NUL-terminated and outlives the
    // call; the returned string is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let d: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .ok()?;
        d.SetTitle(PCWSTR(title.as_ptr())).ok()?;
        d.Show(None).ok()?;
        let path = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const core::ffi::c_void));
        s
    }
}

/// What [`perform`] does with the items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileOp {
    /// Into the destination folder; a name already there gets Windows' "Replace or Skip"
    /// choice, and a copy into the same folder is named "... - Copy".
    Copy,
    Move,
    /// To the Recycle Bin (Windows warns first when an item would be deleted for good).
    Recycle,
    /// Permanently, after Windows' own confirmation.
    Delete,
}

/// Copies, moves or deletes items with the shell's copy engine (`IFileOperation`), the same
/// one File Explorer uses: Windows shows its progress window, conflict choices and errors,
/// owned by `owner`. Blocks until done and runs its own message loop, so call it on a worker
/// thread with its own COM apartment, never inside a window handler. Returns `Ok(false)` when
/// the user cancelled part of it.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileoperation>
pub fn perform(
    owner: Option<crate::Hwnd>,
    op: FileOp,
    items: &[std::path::PathBuf],
    dest: Option<&std::path::Path>,
) -> crate::Result<bool> {
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    use windows::Win32::UI::Shell::{
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_WANTNUKEWARNING,
        FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem,
    };
    let item = |p: &std::path::Path| -> crate::Result<IShellItem> {
        let w = crate::wide(&p.to_string_lossy());
        // SAFETY: NUL-terminated path that outlives the call.
        unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }
    };
    // A copy into the folder an item is already in gets a new name ("... - Copy"), as when
    // Explorer pastes into the same folder; elsewhere a name conflict asks the user.
    let same_folder =
        op == FileOp::Copy && dest.is_some_and(|d| items.iter().any(|p| p.parent() == Some(d)));
    let flags = match op {
        FileOp::Copy if same_folder => {
            FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR | windows::Win32::UI::Shell::FOF_RENAMEONCOLLISION
        }
        FileOp::Copy | FileOp::Move => FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR,
        FileOp::Recycle => {
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE
        }
        FileOp::Delete => FOF_WANTNUKEWARNING,
    };
    // Tests never show the shell's windows: a failure fails instead of asking (they would
    // pop up over whatever the user is doing).
    let flags = if cfg!(test) {
        flags | windows::Win32::UI::Shell::FOF_NO_UI
    } else {
        flags
    };
    // SAFETY: COM is initialized on this thread (documented requirement); interfaces are
    // released on drop. PerformOperations may show the shell's progress, conflict and
    // confirmation windows owned by `owner`.
    unsafe {
        let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        fo.SetOperationFlags(flags)?;
        if let Some(h) = owner {
            fo.SetOwnerWindow(h.raw())?;
        }
        let dest = match (op, dest) {
            (FileOp::Copy | FileOp::Move, Some(d)) => Some(item(d)?),
            (FileOp::Copy | FileOp::Move, None) => return Err(crate::Error::empty()),
            _ => None,
        };
        for p in items {
            let it = item(p)?;
            match (op, &dest) {
                (FileOp::Copy, Some(d)) => fo.CopyItem(&it, d, PCWSTR::null(), None)?,
                (FileOp::Move, Some(d)) => fo.MoveItem(&it, d, PCWSTR::null(), None)?,
                _ => fo.DeleteItem(&it, None)?,
            }
        }
        fo.PerformOperations()?;
        Ok(!fo.GetAnyOperationsAborted()?.as_bool())
    }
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
/// them on the window side. At most every [`Watch::EVERY_MS`] (what changes meanwhile comes
/// with the next one): a program that makes ten thousand files would otherwise fill the
/// window's queue, and what else is posted to it would be lost.
pub struct Watch {
    stop: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    /// How often a window hears of changes at most.
    pub const EVERY_MS: u32 = 50;

    pub fn start(dir: &std::path::Path, win: crate::Win, msg: u32) -> crate::Result<Self> {
        use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
        use windows::Win32::Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME,
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
            FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
        };
        use windows::Win32::System::Threading::{
            CreateEventW, INFINITE, WaitForMultipleObjects, WaitForSingleObject,
        };

        let w = crate::wide(&dir.to_string_lossy());
        // SAFETY: NUL-terminated path; the handle is closed by the worker when it ends.
        let change = unsafe {
            FindFirstChangeNotificationW(
                PCWSTR(w.as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_ATTRIBUTES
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
                    // A moment before the next one, unless it is to stop.
                    // SAFETY: `stop` stays valid until this loop ends, as above.
                    if unsafe { WaitForSingleObject(stop, Self::EVERY_MS) } == WAIT_OBJECT_0 {
                        break;
                    }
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

    /// Whether changes are still heard of: the folder wasn't deleted, its drive not taken
    /// out, its server didn't go.
    pub fn is_on(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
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

/// One entry of a folder listing from [`DirReader`].
pub struct DirEntry<'a> {
    /// The name, UTF-16, not NUL-terminated.
    pub name: &'a [u16],
    /// End of file in bytes (0 for folders).
    pub size: u64,
    /// Bytes it takes up on the disk.
    pub allocated: u64,
    /// `FILE_ATTRIBUTE_*` bits.
    pub attributes: u32,
    /// Last write time, in 100 ns units since 1601 (FILETIME), UTC.
    pub modified: i64,
}

pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE_POINT: u32 = 0x400;

/// Fast folder listing for scans: opens the folder once and reads its entries in 256 KB
/// batches with `GetFileInformationByHandleEx(FileFullDirectoryInfo)`, so a folder of any
/// size costs a handful of calls and no allocation per entry. Reuse one reader per thread.
///
/// <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getfileinformationbyhandleex>
/// <https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_full_dir_info>
pub struct DirReader {
    buf: Vec<u64>,
}

impl Default for DirReader {
    fn default() -> Self {
        Self::new()
    }
}

impl DirReader {
    pub fn new() -> Self {
        Self {
            buf: vec![0u64; 256 * 1024 / 8],
        }
    }

    /// Lists `dir` (UTF-16, NUL-terminated; prefix `\\?\` for long paths), calling `f` for
    /// each entry except `.` and `..`. Fails when the folder cannot be opened (for example
    /// access denied), so callers can tell an unreadable folder from an empty one.
    pub fn read(&mut self, dir: &[u16], mut f: impl FnMut(DirEntry<'_>)) -> crate::Result<()> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE};
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FULL_DIR_INFO, FILE_LIST_DIRECTORY,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileFullDirectoryInfo,
            GetFileInformationByHandleEx, OPEN_EXISTING,
        };
        struct Guard(HANDLE);
        impl Drop for Guard {
            fn drop(&mut self) {
                // SAFETY: the handle was opened by CreateFileW below and is closed once.
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
        debug_assert_eq!(dir.last(), Some(&0));
        // SAFETY: `dir` is NUL-terminated; BACKUP_SEMANTICS is required to open a folder.
        let h = Guard(unsafe {
            CreateFileW(
                PCWSTR(dir.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )?
        });
        let bytes = (self.buf.len() * 8) as u32;
        loop {
            // SAFETY: the buffer is `bytes` long, 8-byte aligned as FILE_FULL_DIR_INFO needs,
            // and outlives the call.
            let r = unsafe {
                GetFileInformationByHandleEx(
                    h.0,
                    FileFullDirectoryInfo,
                    self.buf.as_mut_ptr().cast(),
                    bytes,
                )
            };
            if let Err(e) = r {
                if e.code() == ERROR_NO_MORE_FILES.to_hresult() {
                    return Ok(());
                }
                return Err(e);
            }
            let base = self.buf.as_ptr().cast::<u8>();
            let mut off = 0usize;
            loop {
                let header = core::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
                if off + header > bytes as usize {
                    break;
                }
                // SAFETY: `off` is inside the buffer and the system wrote a whole record there
                // (records are chained by NextEntryOffset within the bytes it returned).
                let info = unsafe {
                    core::ptr::read_unaligned(base.add(off).cast::<FILE_FULL_DIR_INFO>())
                };
                let len = (info.FileNameLength / 2) as usize;
                if off + header + len * 2 > bytes as usize {
                    break;
                }
                // SAFETY: the name directly follows the fixed part of the record, `len` UTF-16
                // units long, inside the buffer (checked above); u16 alignment holds because
                // records are 8-byte aligned and the name offset is even.
                let name = unsafe {
                    core::slice::from_raw_parts(base.add(off + header).cast::<u16>(), len)
                };
                let dots = name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16];
                if !dots {
                    f(DirEntry {
                        name,
                        size: info.EndOfFile.max(0) as u64,
                        allocated: info.AllocationSize.max(0) as u64,
                        attributes: info.FileAttributes,
                        modified: info.LastWriteTime,
                    });
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                off += info.NextEntryOffset as usize;
            }
        }
    }
}

/// Compares names so that "file2" sorts before "file10", and "colibri" before "Windows", as
/// Explorer does. (Case is told apart only in letters of ASCII: names that are to be in order
/// in any script are best compared in lowercase. Names that differ only in case, or in the
/// zeros a number begins with, are then in the order of their bytes.)
pub fn natural(a: &str, b: &str) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    /// A number, without the zeros it begins with, and what comes after it.
    fn number(s: &[u8]) -> (&[u8], &[u8]) {
        let end = s.iter().position(|c| !c.is_ascii_digit());
        let (n, rest) = s.split_at(end.unwrap_or(s.len()));
        let zeros = n.iter().take_while(|c| **c == b'0').count();
        (&n[zeros..], rest)
    }
    // UTF-8 is in the order of its characters. What both begin with is skipped, but not half
    // a number.
    let (whole_a, whole_b) = (a.as_bytes(), b.as_bytes());
    let (mut a, mut b) = (whole_a, whole_b);
    let mut same = a
        .iter()
        .zip(b)
        .take_while(|(x, y)| x.eq_ignore_ascii_case(y))
        .count();
    while same > 0 && a[same - 1].is_ascii_digit() {
        same -= 1;
    }
    (a, b) = (&a[same..], &b[same..]);
    loop {
        match (a, b) {
            ([x, ..], [y, ..]) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let ((na, ra), (nb, rb)) = (number(a), number(b));
                let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if o != Ordering::Equal {
                    return o;
                }
                (a, b) = (ra, rb);
            }
            ([x, ra @ ..], [y, rb @ ..]) if x.eq_ignore_ascii_case(y) => (a, b) = (ra, rb),
            ([], []) => return whole_a.cmp(whole_b),
            // The end of one comes first.
            _ => {
                let lower = |c: &u8| c.to_ascii_lowercase();
                return a.first().map(lower).cmp(&b.first().map(lower));
            }
        }
    }
}

/// An item's name as Explorer shows it (extension hidden or not, as the user set; "Recycle
/// Bin" for its `::{...}` path).
pub fn display_name(path: &str) -> Option<String> {
    use windows::Win32::UI::Shell::{IShellItem, SIGDN_NORMALDISPLAY};
    let w = crate::wide(path);
    // SAFETY: NUL-terminated path; the item is released on drop.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }.ok()?;
    crate::shell::display_name(&item, SIGDN_NORMALDISPLAY)
}

/// A thumbnail of `path` fitting in `px` x `px` (photos, videos, documents with previews), or
/// its icon when there is no thumbnail. Can take a while the first time (the shell generates
/// and caches thumbnails): call it from a worker thread with its own COM apartment.
pub fn thumbnail(path: &str, px: u32) -> Option<Bgra> {
    use windows::Win32::UI::Shell::SIIGBF_RESIZETOFIT;
    shell_picture(path, px, SIIGBF_RESIZETOFIT)
}

/// The picture a file has in it (a song's cover, a frame of a film); none when all there is
/// is an icon. As for [`thumbnail`].
pub fn picture_in(path: &str, px: u32) -> Option<Bgra> {
    use windows::Win32::UI::Shell::{SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY};
    shell_picture(path, px, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)
}

fn shell_picture(path: &str, px: u32, how: windows::Win32::UI::Shell::SIIGBF) -> Option<Bgra> {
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
                how,
            )
            .ok()?;
        crate::shell::take_bitmap(hbm)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn dir_reader_lists_entries_with_sizes() {
        let dir = std::env::temp_dir().join("crowshell-dirreader-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 1234]).unwrap();
        let mut seen = Vec::new();
        let w = crate::wide(&dir.to_string_lossy());
        DirReader::new()
            .read(&w, |e| {
                seen.push((
                    String::from_utf16_lossy(e.name),
                    e.size,
                    e.attributes & ATTR_DIRECTORY != 0,
                ))
            })
            .unwrap();
        seen.sort();
        assert_eq!(
            seen,
            vec![("a.bin".into(), 1234, false), ("sub".into(), 0, true)]
        );
        assert!(
            DirReader::new()
                .read(&crate::wide(&dir.join("missing").to_string_lossy()), |_| {})
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn names_are_compared_as_explorer_does() {
        use core::cmp::Ordering::*;
        let cases = [
            ("file2", "file10", Less),
            ("file10", "file9", Greater),
            ("12x", "1y", Greater),
            // Told apart by their bytes at last, so that the order is the same each time.
            ("a007", "a7", Less),
            ("Windows", "colibri", Greater),
            ("Report", "report", Less),
            ("Report2", "report10", Less),
            ("a007b", "a7a", Greater),
            ("a", "a1", Less),
            ("a1", "a1", Equal),
            ("", "", Equal),
            ("1", "a", Less),
            ("x99z", "x99", Greater),
            ("x100", "x1000", Less),
            ("\u{e9}2", "\u{e9}10", Less),
            ("\u{e8}", "\u{1F600}", Less),
            ("10 20", "10 3", Greater),
        ];
        for (a, b, o) in cases {
            let both = (natural(a, b), natural(b, a));
            assert_eq!(both, (o, o.reverse()), "{a} {b}");
        }
    }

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

#[cfg(test)]
mod op_tests {
    /// Copies and moves real files inside a fresh temp folder (machine dependent; nothing
    /// outside that folder is touched; no Recycle Bin, no confirmation windows).
    #[test]
    #[ignore]
    fn copies_and_moves_in_a_temp_folder() {
        use super::{FileOp, perform};
        let _com = crate::com::init_sta().unwrap();
        let root = std::env::temp_dir().join(format!("crow-fileop-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let f = a.join("note.txt");
        std::fs::write(&f, b"hello").unwrap();
        assert!(perform(None, FileOp::Copy, std::slice::from_ref(&f), Some(&b)).unwrap());
        assert_eq!(std::fs::read(b.join("note.txt")).unwrap(), b"hello");
        // A copy into the same folder gets a new name instead of replacing.
        assert!(perform(None, FileOp::Copy, std::slice::from_ref(&f), Some(&a)).unwrap());
        let names: Vec<_> = std::fs::read_dir(&a)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        println!("after copy into the same folder: {names:?}");
        assert_eq!(names.len(), 2);
        assert!(perform(None, FileOp::Move, std::slice::from_ref(&f), Some(&root)).unwrap());
        assert!(root.join("note.txt").is_file() && !f.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
