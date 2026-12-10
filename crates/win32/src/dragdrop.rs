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
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget,
    IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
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
}

/// A finished drop, for the window to carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub paths: Vec<PathBuf>,
    pub folder: PathBuf,
    pub effect: Effect,
    /// Where the files were, when they are held elsewhere ([`DropState::hold`]).
    pub held: Vec<PathBuf>,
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

/// The drop target's state. OLE calls a registered drop target only on the thread that
/// registered it (its single-threaded apartment), so this never crosses threads.
struct Inner {
    hwnd: HWND,
    win: Win,
    msg: u32,
    state: Rc<RefCell<DropState>>,
    paths: RefCell<Vec<PathBuf>>,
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
        let chosen = folder.as_ref().and_then(|f| {
            choose(
                &self.paths.borrow(),
                f,
                keys.0 & MK_CONTROL.0 != 0,
                keys.0 & MK_SHIFT.0 != 0,
                allowed.0 & DROPEFFECT_COPY.0 != 0,
                allowed.0 & DROPEFFECT_MOVE.0 != 0,
            )
        });
        let own = folder.is_some() && self.state.borrow().rearranging == folder;
        let chosen = if own && keys.0 & MK_CONTROL.0 == 0 {
            (allowed.0 & DROPEFFECT_MOVE.0 != 0).then_some(Effect::Move)
        } else {
            chosen
        };
        let out = match chosen {
            Some(Effect::Copy) => DROPEFFECT_COPY,
            Some(Effect::Move) => DROPEFFECT_MOVE,
            None => DROPEFFECT_NONE,
        };
        // SAFETY: as above.
        if let Some(e) = unsafe { effect.as_mut() } {
            *e = out;
        }
        let hover = chosen.and(folder.clone());
        let changed = {
            let mut st = self.state.borrow_mut();
            let changed = st.hover != hover;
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
        *self.paths.borrow_mut() = data.as_ref().map(hdrop_paths).unwrap_or_default();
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
        if let Some(d) = data.as_ref() {
            *self.paths.borrow_mut() = hdrop_paths(d);
        }
        let done = self.update(keys, pt, effect);
        if let (Some(h), Some(d)) = (self.helper(), data.as_ref()) {
            // SAFETY: as in DragEnter.
            unsafe {
                let _ = h.Drop(d, &POINT { x: pt.x, y: pt.y }, *effect);
            }
        }
        if let Some((folder, eff)) = done {
            let mut paths = std::mem::take(&mut *self.paths.borrow_mut());
            let mut held = Vec::new();
            let (hold, own) = {
                let st = self.state.borrow();
                (st.hold, st.rearranging.as_ref() == Some(&folder))
            };
            if let Some(hold) = hold.filter(|_| !own)
                && data.as_ref().is_some_and(|d| !of_the_shell(d))
                && let Some(new) = hold(&paths, &folder, eff)
            {
                held = std::mem::replace(&mut paths, new);
            }
            let mut st = self.state.borrow_mut();
            st.hover = None;
            if eff == Effect::Move && st.rearranging.as_ref() == Some(&folder) {
                st.rearranged = Some(self.win.screen_to_client(pt.x, pt.y));
            } else {
                st.dropped.push(Dropped {
                    paths,
                    folder,
                    effect: eff,
                    held,
                });
            }
            // We do the move ourselves (an optimized move): tell the source nothing is left
            // for it to delete.
            if eff == Effect::Move {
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
                DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0),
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
