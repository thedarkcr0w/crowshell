//! The steps file operations are made of: copying one file with progress, renaming, the
//! Recycle Bin, who has a file open, and doing a step as an administrator. Nothing here shows
//! a window or asks anything (but Windows' own prompt for administrator rights). Worker
//! threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-copyfile2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileoperationprogresssink>
//! - <https://learn.microsoft.com/en-us/windows/win32/rstmgr/restart-manager-portal>

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Foundation::{
    E_ABORT, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
    ERROR_MORE_DATA, ERROR_NOT_SAME_DEVICE, ERROR_PATH_NOT_FOUND, ERROR_REQUEST_ABORTED,
    ERROR_SHARING_VIOLATION, ERROR_SUCCESS, ERROR_USER_MAPPED_FILE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, COPY_FILE_ALLOW_DECRYPTED_DESTINATION, COPY_FILE_COPY_SYMLINK,
    COPY_FILE_FAIL_IF_EXISTS, COPYFILE2_CALLBACK_CHUNK_FINISHED, COPYFILE2_EXTENDED_PARAMETERS,
    COPYFILE2_MESSAGE, COPYFILE2_MESSAGE_ACTION, COPYFILE2_PROGRESS_CANCEL,
    COPYFILE2_PROGRESS_CONTINUE, CopyFile2, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    GetVolumePathNameW, MOVE_FILE_FLAGS, MOVEFILE_REPLACE_EXISTING, MoveFileExW, OPEN_EXISTING,
};
use windows::Win32::System::RestartManager::{
    RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
};
use windows::Win32::UI::Shell::{
    COPYENGINE_E_ACCESS_DENIED_DEST, COPYENGINE_E_ACCESS_DENIED_SRC,
    COPYENGINE_E_RECYCLE_BIN_NOT_FOUND, COPYENGINE_E_RECYCLE_FORCE_NUKE,
    COPYENGINE_E_RECYCLE_PATH_TOO_LONG, COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
    COPYENGINE_E_REQUIRES_ELEVATION, COPYENGINE_E_SHARING_VIOLATION_DEST,
    COPYENGINE_E_SHARING_VIOLATION_SRC, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
    FOF_SILENT, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FOFX_SHOWELEVATIONPROMPT, FileOperation,
    IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_DESKTOPABSOLUTEPARSING, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, PCWSTR, PWSTR, Ref, implement};

use crate::fileinfo::{is_odd, long, plain};

fn w(p: &Path) -> Vec<u16> {
    crate::fileinfo::long_wide(p)
}

// --- What errors mean -------------------------------------------------------------------------

fn is(e: &crate::Error, codes: &[WIN32_ERROR]) -> bool {
    codes.iter().any(|c| e.code() == c.to_hresult())
}

/// Something with that name is there already.
pub fn exists(e: &crate::Error) -> bool {
    is(e, &[ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS])
}

/// A program has the file open.
pub fn in_use(e: &crate::Error) -> bool {
    is(
        e,
        &[
            ERROR_SHARING_VIOLATION,
            ERROR_LOCK_VIOLATION,
            ERROR_USER_MAPPED_FILE,
        ],
    ) || [
        COPYENGINE_E_SHARING_VIOLATION_DEST,
        COPYENGINE_E_SHARING_VIOLATION_SRC,
    ]
    .contains(&e.code())
}

/// It needs rights this program doesn't have.
pub fn denied(e: &crate::Error) -> bool {
    crate::elevation::denied(e)
        || [
            COPYENGINE_E_ACCESS_DENIED_DEST,
            COPYENGINE_E_ACCESS_DENIED_SRC,
            COPYENGINE_E_REQUIRES_ELEVATION,
        ]
        .contains(&e.code())
}

/// A rename to another drive.
pub fn other_drive(e: &crate::Error) -> bool {
    is(e, &[ERROR_NOT_SAME_DEVICE])
}

/// What went wrong, in words.
pub fn words(e: &crate::Error) -> String {
    let t = e.message().trim().to_string();
    if !t.is_empty() {
        t
    } else if in_use(e) {
        "Another program has it open.".into()
    } else if denied(e) {
        "You don't have the rights to do that here.".into()
    } else {
        format!("Windows says no more than: error {:08X}.", e.code().0)
    }
}

/// It isn't there any more.
pub fn missing(e: &crate::Error) -> bool {
    is(e, &[ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND])
}

// --- Copying and renaming ---------------------------------------------------------------------

struct Listener<'a> {
    on: &'a mut dyn FnMut(u64) -> bool,
}

unsafe extern "system" fn heard(
    m: *const COPYFILE2_MESSAGE,
    context: *const core::ffi::c_void,
) -> COPYFILE2_MESSAGE_ACTION {
    // SAFETY: Windows passes a valid message, whose type says which part of the union it is;
    // the context is the listener that lives in `copy` until CopyFile2 returns, and nothing
    // else uses it meanwhile.
    unsafe {
        if (*m).Type != COPYFILE2_CALLBACK_CHUNK_FINISHED {
            return COPYFILE2_PROGRESS_CONTINUE;
        }
        let done = (*m).Info.ChunkFinished.uliTotalBytesTransferred;
        let l = &mut *(context as *mut Listener<'_>);
        if (l.on)(done) {
            COPYFILE2_PROGRESS_CONTINUE
        } else {
            COPYFILE2_PROGRESS_CANCEL
        }
    }
}

/// Copies a file, with everything that belongs to it, to a name that isn't taken (fails if it
/// is). `on` hears how many bytes are done, and stops it by answering false: `Ok(false)`, and
/// nothing of the copy is left.
pub fn copy(from: &Path, to: &Path, on: &mut dyn FnMut(u64) -> bool) -> crate::Result<bool> {
    match copy_new(from, to, on) {
        Err(e) if exists(&e) => match without_junctions(to) {
            Some(real) => copy_new(from, &real, on),
            None => Err(e),
        },
        r => r,
    }
}

/// Another way to a name Windows says is taken. It says so of any name in a folder that is
/// reached through a junction; by way of the folder itself it can be made. `None` when it is
/// taken, or there is no other way.
fn without_junctions(p: &Path) -> Option<PathBuf> {
    let p = long(p);
    let there = std::fs::symlink_metadata(&p);
    if !there.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return None;
    }
    let real = std::fs::canonicalize(p.parent()?).ok()?;
    Some(real.join(p.file_name()?)).filter(|r| *r != p)
}

fn copy_new(from: &Path, to: &Path, on: &mut dyn FnMut(u64) -> bool) -> crate::Result<bool> {
    let (from, to) = (w(from), w(to));
    let mut listener = Listener { on };
    let params = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS
            | COPY_FILE_COPY_SYMLINK
            | COPY_FILE_ALLOW_DECRYPTED_DESTINATION,
        pfCancel: core::ptr::null_mut(),
        pProgressRoutine: Some(heard),
        pvCallbackContext: (&raw mut listener).cast(),
    };
    // SAFETY: NUL-terminated paths; the parameters and the listener they point to outlive the
    // call.
    let r = unsafe {
        CopyFile2(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            Some(&raw const params),
        )
    };
    match r {
        Ok(()) => Ok(true),
        Err(e) if is(&e, &[ERROR_REQUEST_ABORTED]) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Waits until all of a file is on its drive. Fails when the drive does; one that can't be
/// opened for writing is taken to be there.
pub fn settle(p: &Path) -> std::io::Result<()> {
    use crate::fileinfo::{READ_ONLY, attributes, set_attributes};
    let open = || std::fs::OpenOptions::new().write(true).open(long(p));
    let mut f = open();
    // One that is only to be read can't be opened so.
    if f.is_err() && attributes(p).is_ok_and(|a| a & READ_ONLY != 0) {
        let _ = set_attributes(p, 0, READ_ONLY);
        f = open();
        let _ = set_attributes(p, READ_ONLY, 0);
    }
    f.map_or(Ok(()), |f| f.sync_all())
}

/// Gives a file or folder another name on the same drive. Unless it is to `replace` a file
/// there, it fails if the name is taken. Never copies.
pub fn rename(from: &Path, to: &Path, replace: bool) -> crate::Result<()> {
    let (from, to) = (w(from), w(to));
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        MOVE_FILE_FLAGS(0)
    };
    // SAFETY: NUL-terminated paths that outlive the call.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }
}

/// The drive or mounted folder a path is on: "C:\".
pub fn volume_of(p: &Path) -> Option<String> {
    let mut buf = [0u16; 1024];
    let p = crate::wide(&plain(p).to_string_lossy());
    // SAFETY: NUL-terminated path; the buffer is passed with its length.
    unsafe { GetVolumePathNameW(PCWSTR(p.as_ptr()), &mut buf) }.ok()?;
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&buf[..n]).to_lowercase())
}

/// Whether two paths are the same file or folder, however they are spelled (through a link, a
/// drive that stands for a folder, or a short name).
pub fn same_file(a: &Path, b: &Path) -> bool {
    let id = |p: &Path| -> Option<Id> {
        use windows::Win32::Foundation::CloseHandle;
        let p = w(p);
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: NUL-terminated path; opened for its information only and closed once.
        unsafe {
            let h = CreateFileW(
                PCWSTR(p.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
            .ok()?;
            // (What isn't told stays zero.)
            let _ = GetFileInformationByHandle(h, &mut info);
            let _ = CloseHandle(h);
        }
        Some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    };
    match (id(a), id(b)) {
        (Some(x), Some(y)) => same_by(x, y, a, b),
        // One of them isn't there.
        _ => false,
    }
}

/// The volume's number, and the file's on it.
type Id = (u32, u32, u32);

/// Two files that are there. Some network drives and systems give files no numbers: then by
/// where the paths lead.
fn same_by(x: Id, y: Id, a: &Path, b: &Path) -> bool {
    let none = |i: Id| (i.1, i.2) == (0, 0);
    if !none(x) && !none(y) {
        return x == y;
    }
    let real = |p: &Path| std::fs::canonicalize(long(p)).unwrap_or_else(|_| long(p));
    let real = |p: &Path| real(p).to_string_lossy().to_lowercase();
    real(a) == real(b)
}

// --- The Recycle Bin --------------------------------------------------------------------------

/// What [`recycle`] did.
#[derive(Default, Debug)]
pub struct Recycling {
    /// What went there, and what it is called there ([`crate::recycle::Recycled::parsing`]).
    pub gone: Vec<(PathBuf, String)>,
    /// What can't go to the Recycle Bin (too big, or the drive has none): still there.
    pub kept: Vec<PathBuf>,
    /// What didn't work.
    pub failed: Vec<(PathBuf, crate::Error)>,
}

#[derive(Default)]
struct Heard {
    gone: Vec<(PathBuf, String)>,
    kept: Vec<PathBuf>,
    failed: Vec<(PathBuf, crate::Error)>,
}

/// Hears what becomes of each item, and keeps Windows from deleting for good what can't go to
/// the Recycle Bin.
#[implement(IFileOperationProgressSink)]
struct Sink(Arc<Mutex<Heard>>);

fn path_of(item: &Ref<'_, IShellItem>) -> Option<PathBuf> {
    let item = item.as_ref()?;
    crate::shell::display_name(item, SIGDN_DESKTOPABSOLUTEPARSING).map(PathBuf::from)
}

type Done = crate::Result<()>;

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> Done {
        Ok(())
    }

    fn FinishOperations(&self, _: HRESULT) -> Done {
        Ok(())
    }

    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Done {
        Ok(())
    }

    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Done {
        Ok(())
    }

    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Done {
        Ok(())
    }

    /// Stops everything when an item would be deleted for good: the flag is only there when
    /// it goes to the Recycle Bin.
    fn PreDeleteItem(&self, flags: u32, item: Ref<IShellItem>) -> Done {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 {
            return Ok(());
        }
        if let Some(p) = path_of(&item) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .kept
                .push(p);
        }
        Err(E_ABORT.into())
    }

    /// `new` is what it is in the Recycle Bin; nothing, when it was deleted for good.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperationprogresssink-postdeleteitem>
    fn PostDeleteItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        r: HRESULT,
        new: Ref<IShellItem>,
    ) -> Done {
        if r.is_ok()
            && let (Some(p), Some(new)) = (path_of(&item), path_of(&new))
        {
            let mut heard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            heard.gone.push((p, new.to_string_lossy().into_owned()));
        }
        if r.is_err()
            && let Some(p) = path_of(&item)
        {
            let nuke = [
                COPYENGINE_E_RECYCLE_FORCE_NUKE,
                COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
                COPYENGINE_E_RECYCLE_PATH_TOO_LONG,
                COPYENGINE_E_RECYCLE_BIN_NOT_FOUND,
            ];
            let mut heard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if nuke.contains(&r) {
                heard.kept.push(p);
            } else if r != E_ABORT {
                heard.failed.push((p, r.into()));
            }
        }
        Ok(())
    }

    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Done {
        Ok(())
    }

    fn UpdateProgress(&self, _: u32, _: u32) -> Done {
        Ok(())
    }

    fn ResetTimer(&self) -> Done {
        Ok(())
    }

    fn PauseTimer(&self) -> Done {
        Ok(())
    }

    fn ResumeTimer(&self) -> Done {
        Ok(())
    }
}

/// Moves files and folders to the Recycle Bin, without windows; what can't go there stays
/// where it is ([`Recycling::kept`]). With `admin`, Windows asks for administrator rights
/// where they are needed. Needs a COM apartment.
pub fn recycle(paths: &[PathBuf], admin: bool) -> crate::Result<Recycling> {
    // Windows' Recycle Bin would take another file for one of these ("x" for "x.").
    let (odd, mut todo): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.iter().cloned().partition(|p| is_odd(p));
    let mut out = Recycling {
        kept: odd,
        ..Default::default()
    };
    while !todo.is_empty() {
        let heard = Arc::new(Mutex::new(Heard::default()));
        let r = recycle_once(&todo, admin, heard.clone());
        let heard = std::mem::take(&mut *heard.lock().unwrap_or_else(PoisonError::into_inner));
        let before = todo.len();
        // One that can't go there stops the ones after it: they get another turn.
        let is_in = |v: &[PathBuf], p: &PathBuf| {
            let s = p.to_string_lossy();
            // The thing itself, or something in it.
            v.iter()
                .any(|q| q.to_string_lossy().eq_ignore_ascii_case(&s) || q.starts_with(p))
                // Windows may spell it another way (without short names).
                || v.iter().any(|q| same_file(q, p))
        };
        let failed: Vec<PathBuf> = heard.failed.iter().map(|(p, _)| p.clone()).collect();
        out.kept
            .extend(todo.iter().filter(|p| is_in(&heard.kept, p)).cloned());
        todo.retain(|p| {
            !is_in(&heard.kept, p)
                && !is_in(&failed, p)
                && std::fs::symlink_metadata(long(p)).is_ok()
        });
        out.gone.extend(heard.gone);
        out.failed.extend(heard.failed);
        if todo.len() == before {
            // It got nowhere, and doesn't say why.
            let e = r.err().unwrap_or_else(|| E_ABORT.into());
            out.failed.extend(todo.drain(..).map(|p| (p, e.clone())));
        }
    }
    Ok(out)
}

fn recycle_once(paths: &[PathBuf], admin: bool, heard: Arc<Mutex<Heard>>) -> crate::Result<()> {
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    let mut flags = FOF_ALLOWUNDO
        | FOF_NOCONFIRMATION
        | FOF_SILENT
        | FOF_NOERRORUI
        // Should the sink miss one, Windows asks before it deletes it for good.
        | FOF_WANTNUKEWARNING
        | FOFX_RECYCLEONDELETE;
    if admin {
        flags |= FOFX_SHOWELEVATIONPROMPT;
    }
    let sink: IFileOperationProgressSink = Sink(heard.clone()).into();
    // SAFETY: COM is initialized on this thread; NUL-terminated paths that outlive their
    // calls; interfaces are released on drop.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(flags)?;
        op.Advise(&sink)?;
        for p in paths {
            let w = crate::wide(&plain(p).to_string_lossy());
            match SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(w.as_ptr()), None) {
                Ok(item) => op.DeleteItem(&item, None)?,
                Err(e) => heard
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .failed
                    .push((p.clone(), e)),
            }
        }
        op.PerformOperations()
    }
}

// --- Who has it open --------------------------------------------------------------------------

/// A program that has a file open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub pid: u32,
    pub name: String,
}

/// The programs that have one of these files open (files, not folders).
pub fn users_of(files: &[PathBuf]) -> Vec<User> {
    let names: Vec<Vec<u16>> = files
        .iter()
        .map(|p| crate::wide(&plain(p).to_string_lossy()))
        .collect();
    let pointers: Vec<PCWSTR> = names.iter().map(|n| PCWSTR(n.as_ptr())).collect();
    let mut session = 0;
    // CCH_RM_SESSION_KEY and the NUL.
    let mut key = [0u16; 33];
    let mut out = Vec::new();
    // SAFETY: the key has the room the call asks for; the names are NUL-terminated and
    // outlive the calls; the list is as long as the count passed with it; the session is
    // ended once.
    unsafe {
        if RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) != ERROR_SUCCESS {
            return out;
        }
        if RmRegisterResources(session, Some(&pointers), None, None) == ERROR_SUCCESS {
            let mut list: Vec<RM_PROCESS_INFO> = Vec::new();
            let (mut needed, mut reasons) = (0u32, 0u32);
            // Programs come and go while asking.
            for _ in 0..4 {
                let mut n = list.len() as u32;
                let at = (n > 0).then_some(list.as_mut_ptr());
                match RmGetList(session, &mut needed, &mut n, at, &mut reasons) {
                    ERROR_MORE_DATA => list.resize(needed as usize + 4, Default::default()),
                    ERROR_SUCCESS => {
                        list.truncate(n as usize);
                        break;
                    }
                    _ => {
                        list.clear();
                        break;
                    }
                }
            }
            for p in &list {
                let n = p.strAppName.iter().position(|&c| c == 0).unwrap_or(0);
                out.push(User {
                    pid: p.Process.dwProcessId,
                    name: String::from_utf16_lossy(&p.strAppName[..n]),
                });
            }
        }
        let _ = RmEndSession(session);
    }
    out
}

// --- As an administrator ----------------------------------------------------------------------

/// One step that may need administrator rights.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
        replace: bool,
    },
    MakeFolder(PathBuf),
    DeleteFile(PathBuf),
    DeleteFolder(PathBuf),
}

impl Step {
    /// Does it: `Ok(false)` when `on` stopped it (see [`copy`]).
    pub fn run(&self, on: &mut dyn FnMut(u64) -> bool) -> crate::Result<bool> {
        let io = |r: std::io::Result<()>| r.map(|()| true).map_err(crate::fileinfo::error);
        match self {
            Step::Copy { from, to } => copy(from, to, on),
            Step::Rename { from, to, replace } => rename(from, to, *replace).map(|()| true),
            Step::MakeFolder(p) => match io(std::fs::create_dir(long(p))) {
                Err(e) if exists(&e) => match without_junctions(p) {
                    Some(real) => io(std::fs::create_dir(real)),
                    None => Err(e),
                },
                r => r,
            },
            Step::DeleteFile(p) => {
                // A file that is only to be read can't be deleted as it is.
                let _ = crate::fileinfo::set_attributes(p, 0, crate::fileinfo::READ_ONLY);
                io(std::fs::remove_file(long(p)))
            }
            Step::DeleteFolder(p) => {
                let _ = crate::fileinfo::set_attributes(p, 0, crate::fileinfo::READ_ONLY);
                io(std::fs::remove_dir(long(p)))
            }
        }
    }

    /// As a line of text; `None` for a name that can't be in one.
    fn line(&self) -> Option<String> {
        let (verb, a, b) = match self {
            Step::Copy { from, to } => ("copy", from, Some(to)),
            Step::Rename { from, to, replace } => {
                (if *replace { "replace" } else { "rename" }, from, Some(to))
            }
            Step::MakeFolder(p) => ("make", p, None),
            Step::DeleteFile(p) => ("delete", p, None),
            Step::DeleteFolder(p) => ("remove", p, None),
        };
        let b = b.map_or(Some(""), |p| p.to_str())?;
        let a = a.to_str()?;
        let odd = |s: &str| s.chars().any(char::is_control);
        (!odd(a) && !odd(b)).then(|| format!("{verb}\t{a}\t{b}\n"))
    }

    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.trim_end_matches('\n').split('\t');
        let verb = parts.next()?;
        let from = PathBuf::from(parts.next()?);
        let to = PathBuf::from(parts.next()?);
        Some(match verb {
            "copy" => Step::Copy { from, to },
            "rename" | "replace" => Step::Rename {
                from,
                to,
                replace: verb == "replace",
            },
            "make" => Step::MakeFolder(from),
            "delete" => Step::DeleteFile(from),
            "remove" => Step::DeleteFolder(from),
            _ => return None,
        })
    }
}

/// This program run once more as an administrator, which does steps for us. It ends when
/// this is dropped.
pub struct Helper {
    pipe: std::fs::File,
}

/// What the helper's command line begins with.
pub const HELPER: &str = "--admin-helper";

impl Helper {
    /// Windows asks the user. Fails when they say no.
    pub fn start() -> crate::Result<Self> {
        let name = new_name();
        let pipe = make_pipe(&name)?;
        let exe = crate::elevated::this()?;
        let process = run_as_admin(&exe, &format!("{HELPER} {name}"))?;
        let pid = wait_for(&pipe, &name, &process)?;
        if pid != process.1 {
            return Err(windows::Win32::Foundation::E_ACCESSDENIED.into());
        }
        Ok(Self { pipe })
    }

    /// Does a step with administrator rights.
    pub fn run(&mut self, step: &Step) -> crate::Result<()> {
        use std::io::{Read, Write};
        let line = step.line().ok_or_else(crate::Error::empty)?;
        self.pipe
            .write_all(line.as_bytes())
            .map_err(crate::fileinfo::error)?;
        let mut answer = [0u8; 4];
        self.pipe
            .read_exact(&mut answer)
            .map_err(crate::fileinfo::error)?;
        HRESULT(i32::from_le_bytes(answer)).ok()
    }
}

/// A pipe's name that nobody else knows, which says whose it is.
fn new_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    let random = std::hash::RandomState::new().build_hasher().finish();
    format!(r"\\.\pipe\crowshell-{}-{random:x}", std::process::id())
}

/// The process whose pipe has such a name.
fn maker(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(r"\\.\pipe\crowshell-")?;
    let (pid, random) = rest.split_once('-')?;
    let fits = !random.is_empty() && random.bytes().all(|b| b.is_ascii_hexdigit());
    pid.parse().ok().filter(|_| fits)
}

/// The helper itself: does the steps that arrive, until the pipe closes.
pub fn help(name: &str) -> std::io::Result<()> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::fs::OpenOptionsExt;
    let not_ours = || std::io::Error::other("not one of ours");
    let pid = maker(name).ok_or_else(not_ours)?;
    let pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        // The other end may know who we are, but not act as us.
        .security_qos_flags(windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION.0)
        .open(name)?;
    // What another program made of the same name, when that of the one that started us was
    // gone, has nothing to say here.
    if !crate::elevated::made_by(&pipe, pid) {
        return Err(not_ours());
    }
    let mut out = pipe.try_clone()?;
    for line in BufReader::new(pipe).lines() {
        let code = match Step::parse(&line?) {
            Some(step) => match step.run(&mut |_| true) {
                Ok(_) => 0,
                Err(e) => e.code().0,
            },
            None => windows::Win32::Foundation::E_INVALIDARG.0,
        };
        out.write_all(&code.to_le_bytes())?;
    }
    Ok(())
}

/// A pipe for one client. Its access rules are Windows' default: this account,
/// administrators and Windows itself.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createnamedpipew>
fn make_pipe(name: &str) -> crate::Result<std::fs::File> {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    let name = crate::wide(name);
    // SAFETY: NUL-terminated name; the handle is ours alone and the file closes it.
    unsafe {
        let h = CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            1 << 16,
            1 << 16,
            0,
            None,
        );
        if h.is_invalid() {
            return Err(crate::Error::from_thread());
        }
        Ok(std::fs::File::from_raw_handle(h.0))
    }
}

/// A process handle (closed on drop) and the process' id.
struct Process(isize, u32);

impl Drop for Process {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        // SAFETY: the handle ShellExecuteExW gave us, closed once.
        let _ = unsafe { CloseHandle(HANDLE(self.0 as *mut _)) };
    }
}

fn run_as_admin(program: &str, args: &str) -> crate::Result<Process> {
    use windows::Win32::System::Threading::GetProcessId;
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let (program, args) = (crate::wide(program), crate::wide(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: windows::core::w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and its strings outlive the call; the process handle is ours.
    unsafe {
        ShellExecuteExW(&mut info)?;
        if info.hProcess.is_invalid() {
            return Err(crate::Error::empty());
        }
        Ok(Process(
            info.hProcess.0 as isize,
            GetProcessId(info.hProcess),
        ))
    }
}

/// Waits until somebody opens the pipe: their process id. Should the helper end before it
/// does, or not open it for half a minute, we open it ourselves, which ends the waiting.
fn wait_for(pipe: &std::fs::File, name: &str, process: &Process) -> crate::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::System::Pipes::{ConnectNamedPipe, GetNamedPipeClientProcessId};
    use windows::Win32::System::Threading::WaitForSingleObject;
    let connected = Arc::new(AtomicBool::new(false));
    let (done, name, h) = (connected.clone(), name.to_string(), process.0);
    std::thread::scope(|s| {
        let spawned = std::thread::Builder::new().spawn_scoped(s, move || {
            for _ in 0..150 {
                // SAFETY: the process handle stays open until `wait_for` returns, which waits
                // for this thread.
                let ended = unsafe { WaitForSingleObject(HANDLE(h as *mut _), 200) }.0 == 0;
                if done.load(Ordering::Acquire) {
                    return;
                }
                if ended {
                    break;
                }
            }
            let _ = std::fs::OpenOptions::new().read(true).open(name);
        });
        if spawned.is_err() {
            return Err(crate::Error::empty());
        }
        let at = HANDLE(pipe.as_raw_handle());
        let mut pid = 0;
        // SAFETY: a live pipe, not opened for overlapped use.
        let r = unsafe {
            match ConnectNamedPipe(at, None) {
                Err(e) if !is(&e, &[ERROR_PIPE_CONNECTED]) => Err(e),
                _ => GetNamedPipeClientProcessId(at, &mut pid),
            }
        };
        connected.store(true, Ordering::Release);
        r.map(|()| pid)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("crow-copying-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn files_are_copied_and_renamed() {
        let d = temp("copy");
        let (a, b) = (d.join("a.bin"), d.join("b.bin"));
        std::fs::write(&a, vec![7u8; 5_000_000]).unwrap();
        let mut heard = Vec::new();
        assert!(
            copy(&a, &b, &mut |n| {
                heard.push(n);
                true
            })
            .unwrap()
        );
        assert_eq!(heard.last(), Some(&5_000_000));
        assert_eq!(std::fs::read(&b).unwrap().len(), 5_000_000);
        // Never over what is there.
        assert!(exists(&copy(&a, &b, &mut |_| true).unwrap_err()));
        assert!(exists(&rename(&a, &b, false).unwrap_err()));
        // Stopped: nothing is left.
        let c = d.join("c.bin");
        assert!(!copy(&a, &c, &mut |_| false).unwrap());
        assert!(!c.exists());
        assert!(same_file(&a, &d.join("A.BIN")) && !same_file(&a, &b));
        // Where files have no numbers.
        let same = |a: &Path, b: &Path| same_by((1, 0, 0), (1, 0, 0), a, b);
        assert!(same(&a, &d.join("A.BIN")) && !same(&a, &b));
        assert!(same(&d.join("x").join("..").join("a.bin"), &a));
        assert!(same(&d, &d.canonicalize().unwrap()) && !same(&d, &a));
        assert!(!same_file(&a, &d.join("none")));
        use crate::fileinfo::{READ_ONLY, attributes, set_attributes};
        set_attributes(&b, READ_ONLY, 0).unwrap();
        settle(&b).unwrap();
        assert!(attributes(&b).unwrap() & READ_ONLY != 0);
        set_attributes(&b, 0, READ_ONLY).unwrap();
        rename(&a, &b, true).unwrap();
        assert!(!a.exists() && b.exists());
        assert_eq!(volume_of(&b), volume_of(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// "x." is not "x".
    #[test]
    fn odd_names_are_not_others() {
        let d = temp("odd");
        std::fs::write(d.join("x"), "good").unwrap();
        let odd = d.join("x.");
        std::fs::write(long(&odd), "odd").unwrap();
        // It never gets to the Recycle Bin (which needs no COM here, then).
        let r = recycle(std::slice::from_ref(&odd), false).unwrap();
        assert_eq!((r.kept, r.failed.len()), (vec![odd.clone()], 0));
        assert!(!same_file(&odd, &d.join("x")));
        Step::DeleteFile(odd.clone()).run(&mut |_| true).unwrap();
        assert!(d.join("x").exists() && !long(&odd).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Two threads that copy to one name: one gets it. Also in a folder that is reached
    /// through a junction, where Windows says of every name that it is taken.
    #[test]
    fn one_name_is_had_once() {
        let d = temp("race");
        let (a, b, real) = (d.join("a"), d.join("b"), d.join("real"));
        std::fs::write(&a, "aaaa").unwrap();
        std::fs::write(&b, "bbbb").unwrap();
        std::fs::create_dir(&real).unwrap();
        let link = d.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &real])
            .stdout(std::process::Stdio::null())
            .status();
        assert!(made.unwrap().success());
        Step::MakeFolder(link.join("sub"))
            .run(&mut |_| true)
            .unwrap();
        assert!(real.join("sub").is_dir());
        for i in 0..100 {
            let to = if i % 2 == 0 { &link } else { &real }.join("to");
            let (x, y) = std::thread::scope(|s| {
                let t = s.spawn(|| copy(&a, &to, &mut |_| true).is_ok());
                (copy(&b, &to, &mut |_| true).is_ok(), t.join().unwrap())
            });
            assert!(x != y);
            let got = std::fs::read(&to).unwrap();
            assert_eq!(got, if x { b"bbbb" } else { b"aaaa" });
            std::fs::remove_file(&to).unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn open_files_have_users() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = temp("users");
        let a = d.join("a.txt");
        std::fs::write(&a, "x").unwrap();
        assert_eq!(users_of(std::slice::from_ref(&a)), []);
        let open = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&a)
            .unwrap();
        let e = copy(&a, &d.join("b.txt"), &mut |_| true).unwrap_err();
        assert!(in_use(&e), "{e:?}");
        let users = users_of(std::slice::from_ref(&a));
        assert!(
            users.iter().any(|u| u.pid == std::process::id()),
            "{users:?}"
        );
        drop(open);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// With `CROWSHELL_TEST_RECYCLE` set: a file and a folder of the test's own go to the
    /// Recycle Bin, without a window, and are taken out of it again.
    #[test]
    fn recycles() {
        if std::env::var_os("CROWSHELL_TEST_RECYCLE").is_none() {
            return;
        }
        let _com = crate::com::init_sta().unwrap();
        let d = temp("recycle");
        let (file, dir) = (d.join("crow test.txt"), d.join("crow test folder"));
        std::fs::write(&file, "x").unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("in.txt"), "x").unwrap();
        // One that is open, and one that isn't there.
        use std::os::windows::fs::OpenOptionsExt;
        let busy = d.join("crow busy.txt");
        std::fs::write(&busy, "x").unwrap();
        let open = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&busy)
            .unwrap();
        let all = [file.clone(), busy.clone(), dir.clone(), d.join("no.txt")];
        let t = std::time::Instant::now();
        let r = recycle(&all, false).unwrap();
        println!("in {:?}: {r:?}", t.elapsed());
        drop(open);
        assert!(busy.exists());
        let bin = crate::recycle::list().unwrap();
        let from = "crow-copying-recycle-";
        let ours: Vec<_> = bin
            .iter()
            .filter(|r| r.from.as_ref().is_some_and(|f| f.contains(from)))
            .collect();
        let found = ours.len();
        for r in ours {
            let p = PathBuf::from(&r.parsing);
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            assert!(name.starts_with("$R") && p.to_string_lossy().contains("$Recycle.Bin"));
            let info = p.with_file_name(name.replacen("$R", "$I", 1));
            if p.is_dir() {
                std::fs::remove_dir_all(&p).unwrap();
            } else {
                std::fs::remove_file(&p).unwrap();
            }
            std::fs::remove_file(info).unwrap();
        }
        assert!(found >= 2 && !file.exists() && !dir.exists());
        assert!(r.kept.is_empty());
        let busy_one = |(p, e): &(PathBuf, crate::Error)| same_file(p, &busy) && in_use(e);
        assert_eq!(r.failed.iter().filter(|f| busy_one(f)).count(), 1);
        assert_eq!(r.failed.len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn steps_as_lines() {
        for s in [
            Step::Copy {
                from: r"C:\a b\c".into(),
                to: r"\\?\D:\ü".into(),
            },
            Step::Rename {
                from: "a".into(),
                to: "b".into(),
                replace: true,
            },
            Step::MakeFolder("x".into()),
            Step::DeleteFile("x".into()),
            Step::DeleteFolder("x".into()),
        ] {
            assert_eq!(Step::parse(&s.line().unwrap()), Some(s));
        }
        assert_eq!(Step::MakeFolder("a\tb".into()).line(), None);
        assert_eq!(Step::parse("format\tC:\t"), None);
    }

    /// The helper, on a thread of this process instead of as an administrator.
    #[test]
    fn helper_does_steps() {
        let d = temp("helper");
        let name = new_name();
        let pipe = make_pipe(&name).unwrap();
        // It doesn't listen to another's.
        let me = std::process::id();
        assert_eq!(maker(&name), Some(me));
        for odd in [
            "",
            r"C:\a-1-2",
            r"\\.\pipe\crowshell-x-1",
            r"\\.\pipe\crowshell-1-\..\x",
        ] {
            assert_eq!(maker(odd), None, "{odd}");
        }
        let another = format!(r"\\.\pipe\crowshell-{}-{me:x}", me + 4);
        let theirs = make_pipe(&another).unwrap();
        assert!(help(&another).is_err());
        drop(theirs);
        let helper = std::thread::spawn(move || help(&name));
        use std::os::windows::io::AsRawHandle;
        // SAFETY: a live pipe.
        let r = unsafe {
            windows::Win32::System::Pipes::ConnectNamedPipe(
                windows::Win32::Foundation::HANDLE(pipe.as_raw_handle()),
                None,
            )
        };
        assert!(r.is_ok() || r.is_err_and(|e| e.code().0 as u32 == 0x8007_0217));
        let mut h = Helper { pipe };
        let sub = d.join("sub");
        h.run(&Step::MakeFolder(sub.clone())).unwrap();
        assert!(sub.is_dir());
        let e = h.run(&Step::MakeFolder(sub.clone())).unwrap_err();
        assert!(exists(&e));
        std::fs::write(d.join("a"), "hello").unwrap();
        h.run(&Step::Copy {
            from: d.join("a"),
            to: sub.join("ä b"),
        })
        .unwrap();
        assert_eq!(std::fs::read(sub.join("ä b")).unwrap(), b"hello");
        drop(h);
        assert!(helper.join().unwrap().is_err() || d.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
