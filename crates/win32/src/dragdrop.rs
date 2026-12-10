//! Drag and drop of files, with the shell's own data objects and drag images.
//!
//! **Dropping onto a window** ([`register`]): an `IDropTarget` registered with
//! `RegisterDragDrop`. The window says where things can be dropped by keeping a list of
//! [`Zone`]s (client rectangles and the folder each one stands for) in the shared
//! [`DropState`]; the target hit-tests them itself, because OLE asks for the effect
//! synchronously and the window's handler must not be re-entered. It chooses copy or move as
//! Explorer does (move on the same drive, copy across drives, Ctrl copies, Shift moves) and
//! shows the dragged items' image with `IDropTargetHelper`. A drop is queued in the shared
//! state and announced with a posted message; the window then does the copy or move itself
//! (`files::perform` on its worker). A move done that way is an "optimized move": `Drop`
//! reports `DROPEFFECT_NONE`, so the source never deletes the originals itself.
//!
//! Windows that ask for it ([`DropState`]) also get shortcuts (Alt, or Ctrl and Shift), drags
//! with the right button, after which they ask what to do, and files that are on no disk yet:
//! attachments of mail programs, pictures of a web page ([`unpack`], also for pasting).
//!
//! **Dragging out** ([`drag_files`]): a shell data object for the paths (the same one Explorer
//! makes, with `CF_HDROP` and shell ID lists) handed to `SHDoDragDrop`, which supplies the
//! drag image and the drop source. `SHDoDragDrop` runs a modal loop until the drop, so call
//! it on a worker thread that has its own OLE apartment ([`crate::com::init_ole`]), never in
//! a window handler. The worker attaches its input to the window's thread for the duration,
//! so the drag can take over the mouse the window's thread pressed.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-registerdragdrop>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/oleidl/nn-oleidl-idroptarget>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-idroptargethelper>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shdodragdrop>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/datascenarios#handling-optimized-move-operations>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-attachthreadinput>

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, DVASPECT_CONTENT, FORMATETC,
    IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_SHIFT, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, CLSID_DragDropHelper, IDropTargetHelper, SHCreateShellItemArrayFromIDLists,
    SHDoDragDrop, SHParseDisplayName,
};
use windows_core::{Ref, implement};

use crate::{PxRect, Win};

/// A place on the window that accepts a drop: client pixels, and the folder it drops into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    pub rect: PxRect,
    pub folder: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Copy,
    Move,
    /// Shortcuts to the files; only with [`DropState::links`].
    Link,
}

/// A finished drop, for the window to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub paths: Vec<PathBuf>,
    pub folder: PathBuf,
    pub effect: Effect,
    /// Where the files were, when they are held elsewhere ([`DropState::hold`]).
    pub held: Vec<PathBuf>,
    /// They were dragged with the right button: what is to be done is asked.
    pub ask: bool,
    /// Where they were dropped (client pixels).
    pub at: (i32, i32),
}

/// Gives files that were dropped on a folder other paths, under which they stay when the
/// program they were dragged from deletes its own.
pub type Hold = fn(&[PathBuf], &Path, Effect) -> Option<Vec<PathBuf>>;

/// Shared between the window and its drop target (same thread).
#[derive(Default, Debug)]
pub struct DropState {
    /// Checked last to first: put the general areas first and the specific ones after.
    pub zones: Vec<Zone>,
    /// The folder under the cursor while a drag is over the window (for highlighting).
    pub hover: Option<PathBuf>,
    pub dropped: Vec<Dropped>,
    /// Items of this folder are being dragged by the window itself: dropping them on the
    /// folder again moves them within the view (the desktop's icons).
    pub rearranging: Option<PathBuf>,
    /// Where they were dropped, in client pixels.
    pub rearranged: Option<(i32, i32)>,
    /// For windows that begin to copy after the drop: by then the program that is dragged
    /// from may have deleted what it offered. Asked before the drop ends, about files that
    /// are not the shell's own.
    pub hold: Option<Hold>,
    /// The window makes shortcuts.
    pub links: bool,
    /// The window asks what to do with files that are dragged with the right button.
    pub asks: bool,
    /// Gives a new folder, into which files go that are on no disk yet. They are moved from
    /// there.
    pub unpack: Option<fn() -> Option<PathBuf>>,
    /// Where the mouse is while something that can be dropped is dragged over the window
    /// (client pixels).
    pub over: Option<(i32, i32)>,
}

/// Whether two paths are on the same volume (same drive letter or UNC share).
fn same_volume(a: &Path, b: &Path) -> bool {
    let root = |p: &Path| {
        p.components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
    };
    root(a).is_some() && root(a) == root(b)
}

/// The effect of dropping `paths` into `folder` (pure; unit tested). `None` when the drop
/// would do nothing or be wrong: items already in that folder, or a folder into itself.
pub fn choose(
    paths: &[PathBuf],
    folder: &Path,
    ctrl: bool,
    shift: bool,
    allowed_copy: bool,
    allowed_move: bool,
) -> Option<Effect> {
    if paths.is_empty() || paths.iter().any(|p| folder.starts_with(p)) {
        return None;
    }
    let want = if !ctrl && (shift || paths.iter().all(|p| same_volume(p, folder))) {
        Effect::Move
    } else {
        Effect::Copy
    };
    // Moving into the folder they are in does nothing; copying there makes "- Copy".
    if want == Effect::Move && paths.iter().all(|p| p.parent() == Some(folder)) {
        return None;
    }
    match want {
        Effect::Move if allowed_move => Some(Effect::Move),
        Effect::Copy if allowed_copy => Some(Effect::Copy),
        Effect::Move if allowed_copy && !ctrl && !shift => Some(Effect::Copy),
        _ => None,
    }
}

/// Paths in a data object's `CF_HDROP`, if it carries files.
fn hdrop_paths(data: &IDataObject) -> Vec<PathBuf> {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: core::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: a valid FORMATETC; the medium is released once; the global block is read only
    // while locked and within the size the system reports.
    unsafe {
        let Ok(mut medium) = data.GetData(&fmt) else {
            return Vec::new();
        };
        // What was asked for; a program may give another kind all the same.
        if medium.tymed != TYMED_HGLOBAL.0 as u32 {
            ReleaseStgMedium(&mut medium);
            return Vec::new();
        }
        let mem = medium.u.hGlobal;
        let n = GlobalSize(mem);
        let p = GlobalLock(mem) as *const u8;
        let paths = if p.is_null() {
            Vec::new()
        } else {
            let v = crate::clipboard::parse_hdrop(core::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(mem);
            v
        };
        ReleaseStgMedium(&mut medium);
        paths
    }
}

/// Whether a data object is of files as the shell has them (Explorer's, Files'): those are
/// there to stay. Programs that make files only to be dragged offer their paths, no more.
/// <https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cfstr_shellidlist>
fn of_the_shell(data: &IDataObject) -> bool {
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    // SAFETY: a NUL-terminated name; a valid FORMATETC that outlives its call.
    unsafe {
        let format = RegisterClipboardFormatW(windows::Win32::UI::Shell::CFSTR_SHELLIDLIST);
        let fmt = FORMATETC {
            cfFormat: format as u16,
            ptd: core::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        data.QueryGetData(&fmt).0 == 0
    }
}

/// Stands for files that are on no disk yet: none of the folders there are has them.
const NOWHERE: &str = "nowhere:file";
/// Alt is held (`MK_ALT`).
const ALT: u32 = 0x20;
const RIGHT: u32 = 0x2;

fn global_format(name: windows::core::PCWSTR, lindex: i32, tymed: i32) -> FORMATETC {
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    FORMATETC {
        // SAFETY: a NUL-terminated name that lives as long as the program.
        cfFormat: unsafe { RegisterClipboardFormatW(name) } as u16,
        ptd: core::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex,
        tymed: tymed as u32,
    }
}

fn descriptor() -> FORMATETC {
    let name = windows::Win32::UI::Shell::CFSTR_FILEDESCRIPTORW;
    global_format(name, -1, TYMED_HGLOBAL.0)
}

/// Whether a data object offers files that are on no disk yet.
fn offers_contents(data: &IDataObject) -> bool {
    // SAFETY: a valid FORMATETC that outlives its call.
    unsafe { data.QueryGetData(&descriptor()) }.0 == 0
}

/// A name that a program gives a file, as a path below a folder; `None` when it leads out of
/// it. (Pure; unit tested.)
fn safe_name(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.split(['\\', '/']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        let no = |c: char| "<>:\"|?*".contains(c) || (c as u32) < 32;
        let part: String = part.chars().map(|c| if no(c) { '_' } else { c }).collect();
        let part = part.trim_end_matches([' ', '.']).trim_start();
        if part.is_empty() {
            return None;
        }
        let stem = part.split('.').next().unwrap_or("").trim_end();
        let stem = stem.to_ascii_uppercase();
        let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.ends_with(|c: char| c.is_ascii_digit());
        out.push(if device {
            format!("_{part}")
        } else {
            part.into()
        });
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// What a data object's `CFSTR_FILEDESCRIPTORW` says: each file's name, whether it is a
/// folder, and how big it is, when that is known.
fn descriptors(data: &IDataObject) -> Vec<(String, bool, Option<u64>)> {
    use windows::Win32::UI::Shell::{FD_ATTRIBUTES, FD_FILESIZE, FILEDESCRIPTORW};
    const DIRECTORY: u32 = 0x10;
    let mut out = Vec::new();
    // SAFETY: a valid FORMATETC; the medium is released once; the block is read only while it
    // is locked, and only as far as the system says it goes.
    unsafe {
        let Ok(mut medium) = data.GetData(&descriptor()) else {
            return out;
        };
        let mem = medium.u.hGlobal;
        let size = GlobalSize(mem);
        let p = GlobalLock(mem) as *const u8;
        if !p.is_null() && size >= 4 {
            let one = size_of::<FILEDESCRIPTORW>();
            let n = (p as *const u32).read_unaligned() as usize;
            for i in 0..n.min((size - 4) / one) {
                let d = (p.add(4 + i * one) as *const FILEDESCRIPTORW).read_unaligned();
                let (flags, attrs) = (d.dwFlags, d.dwFileAttributes);
                let chars = d.cFileName;
                let end = chars.iter().position(|c| *c == 0).unwrap_or(chars.len());
                let has = |f: i32| flags & f as u32 != 0;
                let size = u64::from(d.nFileSizeHigh) << 32 | u64::from(d.nFileSizeLow);
                out.push((
                    String::from_utf16_lossy(&chars[..end]),
                    has(FD_ATTRIBUTES.0) && attrs & DIRECTORY != 0,
                    has(FD_FILESIZE.0).then_some(size),
                ));
            }
            let _ = GlobalUnlock(mem);
        }
        ReleaseStgMedium(&mut medium);
    }
    out
}

/// Writes file `i` of a data object (`CFSTR_FILECONTENTS`).
fn write_contents(data: &IDataObject, i: usize, size: Option<u64>, to: &Path) -> crate::Result<()> {
    use std::io::Write;
    use windows::Win32::System::Com::StructuredStorage::StgCreateDocfile;
    use windows::Win32::System::Com::{
        STGC_DEFAULT, STGM_CREATE, STGM_READWRITE, STGM_SHARE_EXCLUSIVE, STREAM_SEEK_SET,
        TYMED_ISTORAGE, TYMED_ISTREAM,
    };
    let any = TYMED_ISTREAM.0 | TYMED_HGLOBAL.0 | TYMED_ISTORAGE.0;
    let name = windows::Win32::UI::Shell::CFSTR_FILECONTENTS;
    let failed = |_: std::io::Error| crate::Error::empty();
    // SAFETY: a valid FORMATETC; the medium says which of its members is there, and is
    // released once; blocks are read only while locked and as far as they go; a buffer is as
    // long as is said.
    unsafe {
        let mut medium = data.GetData(&global_format(name, i as i32, any))?;
        let r = (|| -> crate::Result<()> {
            match medium.tymed {
                t if t == TYMED_ISTREAM.0 as u32 => {
                    let stream = (*medium.u.pstm).clone().ok_or_else(crate::Error::empty)?;
                    let _ = stream.Seek(0, STREAM_SEEK_SET, None);
                    let mut f = std::fs::File::create_new(to).map_err(failed)?;
                    let mut buf = vec![0u8; 256 << 10];
                    loop {
                        let mut got = 0u32;
                        stream
                            .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut got))
                            .ok()?;
                        if got == 0 {
                            return Ok(());
                        }
                        f.write_all(&buf[..got as usize]).map_err(failed)?;
                    }
                }
                t if t == TYMED_HGLOBAL.0 as u32 => {
                    let mem = medium.u.hGlobal;
                    let there = GlobalSize(mem);
                    let p = GlobalLock(mem) as *const u8;
                    let n = size.map_or(there, |s| (s as usize).min(there));
                    let bytes = match p.is_null() {
                        true if n > 0 => return Err(crate::Error::from_thread()),
                        true => &[],
                        false => core::slice::from_raw_parts(p, n),
                    };
                    let r = std::fs::File::create_new(to).and_then(|mut f| f.write_all(bytes));
                    let _ = GlobalUnlock(mem);
                    r.map_err(failed)
                }
                // Mails of Outlook.
                t if t == TYMED_ISTORAGE.0 as u32 => {
                    let from = (*medium.u.pstg).clone().ok_or_else(crate::Error::empty)?;
                    let w = crate::wide(&to.to_string_lossy());
                    let mode = STGM_CREATE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE;
                    let w = windows::core::PCWSTR(w.as_ptr());
                    let file = StgCreateDocfile(w, mode, None)?;
                    from.CopyTo(None, None, &file)?;
                    file.Commit(STGC_DEFAULT.0 as u32)
                }
                _ => Err(crate::Error::empty()),
            }
        })();
        ReleaseStgMedium(&mut medium);
        r
    }
}

/// Puts the files that a data object offers, and that are on no disk yet, into a folder.
/// Returns what is in it then.
/// <https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cfstr_filedescriptor>
fn contents(data: &IDataObject, dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for (i, (name, is_dir, size)) in descriptors(data).into_iter().enumerate() {
        let Some(below) = safe_name(&name) else {
            continue;
        };
        let mut to = dir.join(&below);
        if let Some(up) = to.parent() {
            let _ = std::fs::create_dir_all(up);
        }
        let done = if is_dir {
            std::fs::create_dir_all(&to).is_ok()
        } else {
            // Two of one name: both.
            let stem = to.file_stem().map(|s| s.to_string_lossy().into_owned());
            let ext = to.extension().map(|s| s.to_string_lossy().into_owned());
            for n in 2.. {
                if !to.exists() {
                    break;
                }
                let ext = ext.as_ref().map_or(String::new(), |e| format!(".{e}"));
                let stem = stem.as_deref().unwrap_or_default();
                to.set_file_name(format!("{stem} ({n}){ext}"));
            }
            let r = write_contents(data, i, size, &to);
            if let Err(e) = &r {
                eprintln!("{name} isn't given: {e}");
                let _ = std::fs::remove_file(&to);
            }
            r.is_ok()
        };
        let top = to.strip_prefix(dir).ok();
        let top = top.and_then(|t| t.components().next());
        if let Some(top) = top.map(|t| dir.join(t)).filter(|_| done)
            && !out.contains(&top)
        {
            out.push(top);
        }
    }
    out
}

/// Whether there are files on the clipboard that are on no disk yet: attachments of a mail,
/// files of another PC by Remote Desktop.
pub fn can_unpack() -> bool {
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    // SAFETY: a plain query.
    unsafe { IsClipboardFormatAvailable(u32::from(descriptor().cfFormat)) }.is_ok()
}

/// Puts them into a folder. Waits for the program that has them: worker threads with
/// [`crate::com::init_ole`] only.
/// <https://learn.microsoft.com/en-us/windows/win32/api/ole2/nf-ole2-olegetclipboard>
pub fn unpack(dir: &Path) -> crate::Result<Vec<PathBuf>> {
    // SAFETY: OLE is initialized on this thread; the interface is released on drop.
    let data = unsafe { windows::Win32::System::Ole::OleGetClipboard() }?;
    Ok(contents(&data, dir))
}

/// The drop target's state. OLE calls a registered drop target only on the thread that
/// registered it (its single-threaded apartment), so this never crosses threads.
struct Inner {
    hwnd: HWND,
    win: Win,
    msg: u32,
    state: Rc<RefCell<DropState>>,
    paths: RefCell<Vec<PathBuf>>,
    /// They are on no disk yet.
    nowhere: core::cell::Cell<bool>,
    /// They are dragged with the right button.
    right: core::cell::Cell<bool>,
    /// Draws the dragged items' picture; made when something is first dragged here, as it
    /// takes 2 MB (the drop still works without it).
    helper: core::cell::OnceCell<Option<IDropTargetHelper>>,
}

/// Lets thread-confined state live in a COM object type, which must be `Send + Sync`.
struct ThreadBound<T>(T);
// SAFETY: the value is created on the registering thread and only used there: OLE dispatches
// every IDropTarget call to the apartment that registered the target, and the last release
// happens there too (RevokeDragDrop in `Registration::drop`, on the window's thread).
unsafe impl<T> Send for ThreadBound<T> {}
// SAFETY: as above; no two threads ever reach it.
unsafe impl<T> Sync for ThreadBound<T> {}

#[implement(IDropTarget)]
struct Target(ThreadBound<Inner>);

impl core::ops::Deref for Target {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0.0
    }
}

impl Inner {
    fn helper(&self) -> Option<&IDropTargetHelper> {
        let make = || {
            // SAFETY: COM/OLE is initialized on this thread (a requirement of `register`).
            unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok()
        };
        self.helper.get_or_init(make).as_ref()
    }

    /// The folder under a screen point, if any zone holds it.
    fn folder_at(&self, pt: &POINTL) -> Option<PathBuf> {
        let (x, y) = self.win.screen_to_client(pt.x, pt.y);
        let st = self.state.borrow();
        st.zones
            .iter()
            .rev()
            .find(|z| x >= z.rect.left && x < z.rect.right && y >= z.rect.top && y < z.rect.bottom)
            .map(|z| z.folder.clone())
    }

    /// Picks the effect, updates the highlight, and writes the effect back for OLE.
    fn update(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Option<(PathBuf, Effect)> {
        // SAFETY: OLE passes a valid in/out pointer holding the source's allowed effects.
        let allowed = unsafe { effect.as_ref() }.map_or(DROPEFFECT_NONE, |e| *e);
        let folder = self.folder_at(pt);
        // (When they are dropped, no button is held any more.)
        self.right
            .set(keys.0 & RIGHT != 0 || self.right.get() && keys.0 & 1 == 0);
        let (links, right) = {
            let st = self.state.borrow();
            (st.links, st.asks && self.right.get())
        };
        let may = |e: DROPEFFECT| allowed.0 & e.0 != 0;
        let (ctrl, shift) = (keys.0 & MK_CONTROL.0 != 0, keys.0 & MK_SHIFT.0 != 0);
        let chosen = folder.as_ref().and_then(|f| {
            let paths = self.paths.borrow();
            let some = !paths.is_empty() && !self.nowhere.get();
            let link = keys.0 & ALT != 0 && !ctrl && !shift || ctrl && shift;
            if links && link && some && may(DROPEFFECT_LINK) {
                return Some(Effect::Link);
            }
            let copy = may(DROPEFFECT_COPY);
            let e = choose(&paths, f, ctrl, shift, copy, may(DROPEFFECT_MOVE));
            // To where they are already: what is done is only asked.
            let asked = right && some && copy && !paths.iter().any(|p| f.starts_with(p));
            e.or_else(|| asked.then_some(Effect::Copy))
        });
        let own = folder.is_some() && self.state.borrow().rearranging == folder && !right;
        let chosen = if own && keys.0 & MK_CONTROL.0 == 0 {
            (allowed.0 & DROPEFFECT_MOVE.0 != 0).then_some(Effect::Move)
        } else {
            chosen
        };
        let out = match chosen {
            Some(Effect::Copy) => DROPEFFECT_COPY,
            Some(Effect::Move) => DROPEFFECT_MOVE,
            Some(Effect::Link) => DROPEFFECT_LINK,
            None => DROPEFFECT_NONE,
        };
        // SAFETY: as above.
        if let Some(e) = unsafe { effect.as_mut() } {
            *e = out;
        }
        let hover = chosen.and(folder.clone());
        let changed = {
            let mut st = self.state.borrow_mut();
            let first = st.over.is_none() && !self.paths.borrow().is_empty();
            if !self.paths.borrow().is_empty() {
                st.over = Some(self.win.screen_to_client(pt.x, pt.y));
            }
            let changed = st.hover != hover || first;
            st.hover = hover;
            changed
        };
        if changed {
            self.win.post(self.msg, 0, 0);
        }
        Some((folder?, chosen?))
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        let mut paths = data.as_ref().map(hdrop_paths).unwrap_or_default();
        let nowhere = paths.is_empty()
            && self.state.borrow().unpack.is_some()
            && data.as_ref().is_some_and(offers_contents);
        if nowhere {
            paths = vec![NOWHERE.into()];
        }
        self.nowhere.set(nowhere);
        self.right.set(false);
        *self.paths.borrow_mut() = paths;
        self.update(keys, pt, effect);
        if let (Some(h), Some(d)) = (self.helper(), data.as_ref()) {
            // SAFETY: OLE's data object and effect pointer are valid for this call.
            unsafe {
                let _ = h.DragEnter(self.hwnd, d, &POINT { x: pt.x, y: pt.y }, *effect);
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        self.update(keys, pt, effect);
        if let Some(h) = self.helper() {
            // SAFETY: as in DragEnter.
            unsafe {
                let _ = h.DragOver(&POINT { x: pt.x, y: pt.y }, *effect);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows_core::Result<()> {
        self.paths.borrow_mut().clear();
        self.state.borrow_mut().over = None;
        if self.state.borrow_mut().hover.take().is_some() {
            self.win.post(self.msg, 0, 0);
        }
        if let Some(h) = self.helper() {
            // SAFETY: a plain call on the helper.
            unsafe {
                let _ = h.DragLeave();
            }
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        if let Some(d) = data.as_ref().filter(|_| !self.nowhere.get()) {
            *self.paths.borrow_mut() = hdrop_paths(d);
        }
        let mut done = self.update(keys, pt, effect);
        self.state.borrow_mut().over = None;
        if self.nowhere.get()
            && let (Some((_, eff)), Some(d)) = (&mut done, data.as_ref())
        {
            // They are put somewhere, and moved from there.
            let dir = self.state.borrow().unpack.and_then(|f| f());
            let got = dir.map(|dir| contents(d, &dir)).unwrap_or_default();
            if got.is_empty() {
                done = None;
            } else {
                *eff = Effect::Move;
                *self.paths.borrow_mut() = got;
            }
        }
        if let (Some(h), Some(d)) = (self.helper(), data.as_ref()) {
            // SAFETY: as in DragEnter.
            unsafe {
                let _ = h.Drop(d, &POINT { x: pt.x, y: pt.y }, *effect);
            }
        }
        if let Some((folder, eff)) = done {
            let mut paths = std::mem::take(&mut *self.paths.borrow_mut());
            let mut held = Vec::new();
            let (hold, own, ask) = {
                let st = self.state.borrow();
                let ask = st.asks && self.right.get();
                let own = st.rearranging.as_ref() == Some(&folder) && !ask;
                (st.hold, own, ask)
            };
            let hold = hold.filter(|_| !own && !self.nowhere.get());
            if let Some(hold) = hold
                && data.as_ref().is_some_and(|d| !of_the_shell(d))
                && let Some(new) = hold(&paths, &folder, eff)
            {
                held = std::mem::replace(&mut paths, new);
            }
            let mut st = self.state.borrow_mut();
            st.hover = None;
            let at = self.win.screen_to_client(pt.x, pt.y);
            if eff == Effect::Move && own {
                st.rearranged = Some(at);
            } else {
                st.dropped.push(Dropped {
                    paths,
                    folder,
                    effect: eff,
                    held,
                    ask,
                    at,
                });
            }
            // We do the move ourselves (an optimized move): tell the source nothing is left
            // for it to delete.
            if eff == Effect::Move && !self.nowhere.get() || ask {
                // SAFETY: as in `update`.
                if let Some(e) = unsafe { effect.as_mut() } {
                    *e = DROPEFFECT_NONE;
                }
            }
        } else {
            self.state.borrow_mut().hover = None;
        }
        self.win.post(self.msg, 0, 0);
        Ok(())
    }
}

/// A window registered for drops; revokes the registration when dropped.
pub struct Registration {
    hwnd: HWND,
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: revokes the registration made in `register` for this window.
        let _ = unsafe { RevokeDragDrop(self.hwnd) };
    }
}

/// Lets files be dropped onto `win`: `msg` is posted when the highlight changes or something
/// was dropped (read `state`). The thread must have an OLE apartment
/// ([`crate::com::init_ole`]) and pump messages.
pub fn register(win: Win, msg: u32, state: Rc<RefCell<DropState>>) -> crate::Result<Registration> {
    let hwnd = win.hwnd().raw();
    let target: IDropTarget = Target(ThreadBound(Inner {
        hwnd,
        win,
        msg,
        state,
        paths: RefCell::new(Vec::new()),
        nowhere: Default::default(),
        right: Default::default(),
        helper: Default::default(),
    }))
    .into();
    // SAFETY: our own live window; OLE keeps a reference to the target until revoked.
    unsafe { RegisterDragDrop(hwnd, &target)? };
    Ok(Registration { hwnd })
}

/// Drags `paths` (from one folder) out of `owner`'s window, as Explorer does; blocks until the
/// drop or cancel. Returns the effect the target reported (`None`: cancelled). Call it on a
/// worker thread with [`crate::com::init_ole`], while the left button is still down.
pub fn drag_files(owner: crate::Hwnd, paths: &[PathBuf]) -> crate::Result<Option<Effect>> {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    for p in paths {
        let w = crate::wide(&p.to_string_lossy());
        let mut pidl: *mut ITEMIDLIST = core::ptr::null_mut();
        // SAFETY: NUL-terminated path; the returned ID list is ours and freed below.
        if unsafe {
            SHParseDisplayName(windows::core::PCWSTR(w.as_ptr()), None, &mut pidl, 0, None)
        }
        .is_ok()
            && !pidl.is_null()
        {
            pidls.push(pidl);
        }
    }
    let result = (|| {
        let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
        // SAFETY: the ID lists are valid for the call; the array and data object are released
        // on drop. The input attachment is undone on every path.
        unsafe {
            let items = SHCreateShellItemArrayFromIDLists(&list)?;
            let data: IDataObject = items.BindToHandler(None, &BHID_DataObject)?;
            let me = GetCurrentThreadId();
            let ui = GetWindowThreadProcessId(owner.raw(), None);
            let attached = ui != 0 && ui != me && AttachThreadInput(me, ui, true).as_bool();
            let r = SHDoDragDrop(
                None,
                &data,
                None::<&windows::Win32::System::Ole::IDropSource>,
                DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0),
            );
            if attached {
                let _ = AttachThreadInput(me, ui, false);
            }
            // DRAGDROP_S_DROP (0x40100) or DRAGDROP_S_CANCEL (0x40101) both arrive as Ok.
            Ok(match r {
                Ok(e) if e.0 & DROPEFFECT_MOVE.0 != 0 => Some(Effect::Move),
                Ok(e) if e.0 & DROPEFFECT_COPY.0 != 0 => Some(Effect::Copy),
                Ok(_) => None,
                Err(e) => return Err(e),
            })
        }
    })();
    for p in pidls {
        // SAFETY: each ID list came from SHParseDisplayName and is freed once.
        unsafe { CoTaskMemFree(Some(p as *const core::ffi::c_void)) };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{Effect, choose};

    /// What tells the shell's files from others.
    #[test]
    fn the_shells_files_are_known() {
        use super::*;
        use windows::core::PCWSTR;
        let _com = crate::com::init_sta().unwrap();
        let w = crate::wide(r"C:\Windows\notepad.exe");
        let mut pidl: *mut ITEMIDLIST = core::ptr::null_mut();
        // SAFETY: as in `drag_files`.
        unsafe {
            SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).unwrap();
            let items = SHCreateShellItemArrayFromIDLists(&[pidl as *const _]).unwrap();
            let data: IDataObject = items.BindToHandler(None, &BHID_DataObject).unwrap();
            assert!(of_the_shell(&data));
            assert_eq!(
                hdrop_paths(&data),
                [PathBuf::from(r"C:\Windows\notepad.exe")]
            );
            CoTaskMemFree(Some(pidl as *const core::ffi::c_void));
        }
    }

    use std::path::{Path, PathBuf};

    /// Files of a program that has none on a disk, as they come out of it.
    #[test]
    fn files_that_are_nowhere_are_written() {
        use super::*;
        use windows::Win32::System::Com::{STGMEDIUM, TYMED_ISTREAM};
        use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc};
        use windows::Win32::UI::Shell::{FD_FILESIZE, FILEDESCRIPTORW, SHCreateMemStream};

        #[implement(IDataObject)]
        struct Offer;
        impl windows::Win32::System::Com::IDataObject_Impl for Offer_Impl {
            fn GetData(&self, f: *const FORMATETC) -> windows_core::Result<STGMEDIUM> {
                // SAFETY: the test's own FORMATETC; memory that is written as far as it goes.
                unsafe {
                    let f = &*f;
                    let mut m = STGMEDIUM::default();
                    if f.cfFormat == descriptor().cfFormat {
                        let one = size_of::<FILEDESCRIPTORW>();
                        let mem = GlobalAlloc(GMEM_MOVEABLE, 4 + 3 * one)?;
                        let p = GlobalLock(mem) as *mut u8;
                        (p as *mut u32).write_unaligned(3);
                        for (i, name) in ["a\\b.txt", "c:d?.txt", "..\\evil"].iter().enumerate() {
                            let mut d = FILEDESCRIPTORW {
                                dwFlags: FD_FILESIZE.0 as u32,
                                nFileSizeLow: 5,
                                ..Default::default()
                            };
                            let mut chars = [0u16; 260];
                            for (c, to) in name.encode_utf16().zip(&mut chars) {
                                *to = c;
                            }
                            d.cFileName = chars;
                            (p.add(4 + i * one) as *mut FILEDESCRIPTORW).write_unaligned(d);
                        }
                        let _ = GlobalUnlock(mem);
                        m.tymed = TYMED_HGLOBAL.0 as u32;
                        m.u.hGlobal = mem;
                    } else if f.lindex == 0 {
                        m.tymed = TYMED_ISTREAM.0 as u32;
                        m.u.pstm = core::mem::ManuallyDrop::new(SHCreateMemStream(Some(b"hello")));
                    } else {
                        // More than it says there is.
                        let mem = GlobalAlloc(GMEM_MOVEABLE, 64)?;
                        let p = GlobalLock(mem) as *mut u8;
                        core::ptr::copy_nonoverlapping(b"world!".as_ptr(), p, 6);
                        let _ = GlobalUnlock(mem);
                        m.tymed = TYMED_HGLOBAL.0 as u32;
                        m.u.hGlobal = mem;
                    }
                    Ok(m)
                }
            }
            fn GetDataHere(
                &self,
                _: *const FORMATETC,
                _: *mut STGMEDIUM,
            ) -> windows_core::Result<()> {
                Err(crate::Error::empty())
            }
            fn QueryGetData(&self, f: *const FORMATETC) -> windows_core::HRESULT {
                // SAFETY: as above.
                let known = unsafe { (*f).cfFormat } == descriptor().cfFormat;
                windows_core::HRESULT(i32::from(!known))
            }
            fn GetCanonicalFormatEtc(
                &self,
                _: *const FORMATETC,
                _: *mut FORMATETC,
            ) -> windows_core::HRESULT {
                windows_core::HRESULT(1)
            }
            fn SetData(
                &self,
                _: *const FORMATETC,
                _: *const STGMEDIUM,
                _: windows_core::BOOL,
            ) -> windows_core::Result<()> {
                Err(crate::Error::empty())
            }
            fn EnumFormatEtc(
                &self,
                _: u32,
            ) -> windows_core::Result<windows::Win32::System::Com::IEnumFORMATETC> {
                Err(crate::Error::empty())
            }
            fn DAdvise(
                &self,
                _: *const FORMATETC,
                _: u32,
                _: Ref<windows::Win32::System::Com::IAdviseSink>,
            ) -> windows_core::Result<u32> {
                Err(crate::Error::empty())
            }
            fn DUnadvise(&self, _: u32) -> windows_core::Result<()> {
                Ok(())
            }
            fn EnumDAdvise(
                &self,
            ) -> windows_core::Result<windows::Win32::System::Com::IEnumSTATDATA> {
                Err(crate::Error::empty())
            }
        }

        let _com = crate::com::init_ole().unwrap();
        let data: IDataObject = Offer.into();
        assert!(offers_contents(&data));
        assert!(hdrop_paths(&data).is_empty());
        let d = std::env::temp_dir().join(format!("crow-nowhere-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let got = contents(&data, &d);
        assert_eq!(got, [d.join("a"), d.join("c_d_.txt")]);
        let text = |p: &str| std::fs::read_to_string(d.join(p)).unwrap();
        assert_eq!(
            (text("a\\b.txt").as_str(), text("c_d_.txt").as_str()),
            ("hello", "world")
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn names_stay_in_the_folder() {
        use super::safe_name;
        assert_eq!(safe_name("a/b.txt"), Some(p("a\\b.txt")));
        assert_eq!(safe_name("\\\\x\\y"), Some(p("x\\y")));
        assert_eq!(safe_name("C:\\x"), Some(p("C_\\x")));
        assert_eq!(safe_name("..\\x"), None);
        assert_eq!(safe_name("a\\.. \\x"), None);
        assert_eq!(safe_name("nul.txt"), Some(p("_nul.txt")));
        assert_eq!(safe_name(""), None);
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn explorer_rules_for_copy_and_move() {
        let items = [p(r"C:\a\x.txt")];
        // Same drive moves, another drive copies.
        assert_eq!(
            choose(&items, Path::new(r"C:\b"), false, false, true, true),
            Some(Effect::Move)
        );
        assert_eq!(
            choose(&items, Path::new(r"D:\b"), false, false, true, true),
            Some(Effect::Copy)
        );
        // Ctrl copies, Shift moves.
        assert_eq!(
            choose(&items, Path::new(r"C:\b"), true, false, true, true),
            Some(Effect::Copy)
        );
        assert_eq!(
            choose(&items, Path::new(r"D:\b"), false, true, true, true),
            Some(Effect::Move)
        );
        // Into its own folder: a move does nothing; a copy is fine.
        assert_eq!(
            choose(&items, Path::new(r"C:\a"), false, false, true, true),
            None
        );
        assert_eq!(
            choose(&items, Path::new(r"C:\a"), true, false, true, true),
            Some(Effect::Copy)
        );
        // A folder into itself or its own subfolder: never.
        let dir = [p(r"C:\a")];
        assert_eq!(
            choose(&dir, Path::new(r"C:\a\sub"), false, false, true, true),
            None
        );
        assert_eq!(
            choose(&dir, Path::new(r"C:\a"), true, false, true, true),
            None
        );
        // The source allows only copying (a browser download, say).
        assert_eq!(
            choose(&items, Path::new(r"C:\b"), false, false, true, false),
            Some(Effect::Copy)
        );
        assert_eq!(
            choose(&items, Path::new(r"C:\b"), false, true, true, false),
            None
        );
        assert_eq!(
            choose(&[], Path::new(r"C:\b"), false, false, true, true),
            None
        );
    }
}
