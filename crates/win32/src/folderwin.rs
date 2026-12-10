//! Folder windows of Explorer's that other programs open ("Show in folder"): which folder one
//! shows, and what is selected in it. Asking starts nothing: the list of them
//! (`ShellWindows`) is kept by a process of its own.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/exdisp/nn-exdisp-ishellwindows>
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/internet-explorer/ie-developer/platform-apis/aa752127(v=vs.85)> (`IWebBrowser2`)
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/shellfolderview>
//!
//! Blocks: worker threads with a COM apartment only.

use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    Folder2, IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
use windows::core::{Interface, PCWSTR};

use crate::Hwnd;

/// The class of these windows.
pub const CLASS: &str = "CabinetWClass";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    /// A path, or "::{...}" for what is no folder on a disk.
    pub folder: String,
    /// The first thing selected in it.
    pub selected: Option<String>,
}

/// Whether a window is a folder window of Explorer's.
pub fn is_one(h: Hwnd) -> bool {
    h.class_name() == CLASS && is_explorers(h)
}

fn is_explorers(h: Hwnd) -> bool {
    let exe = h
        .process_id()
        .and_then(|p| crate::process::image_path(p).ok());
    exe.is_some_and(|e| e.to_lowercase().ends_with(r"\explorer.exe"))
}

/// What such a window shows; `None` when it isn't known (yet).
pub fn read(h: Hwnd) -> crate::Result<Option<Shown>> {
    // SAFETY: COM is initialized on this thread; interfaces are released on drop; variants
    // and texts own what is in them.
    unsafe {
        let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        for i in 0..all.Count()? {
            let Ok(one) = all.Item(&VARIANT::from(i)) else {
                continue;
            };
            let Ok(browser) = one.cast::<IWebBrowser2>() else {
                continue;
            };
            if browser.HWND().ok().map(|w| w.0) != Some(h.raw().0 as isize) {
                continue;
            }
            let view: IShellFolderViewDual = browser.Document()?.cast()?;
            let folder = view.Folder()?.cast::<Folder2>()?.Self_()?.Path()?;
            let selected = view
                .SelectedItems()
                .and_then(|all| all.Item(&VARIANT::from(0i32)))
                .and_then(|one| one.Path())
                .ok();
            return Ok(Some(Shown {
                folder: String::from_utf16_lossy(&folder),
                selected: selected
                    .map(|s| String::from_utf16_lossy(&s))
                    .filter(|s| !s.is_empty()),
            }));
        }
    }
    Ok(None)
}

/// The windows on the screen of a process.
pub fn visible_of(pid: u32) -> Vec<Hwnd> {
    let mut out = Vec::new();
    let mut after = None;
    // As many as there can be.
    for _ in 0..20_000 {
        // SAFETY: `after` is a top-level window returned before, or none.
        match unsafe { FindWindowExW(None, after, PCWSTR::null(), PCWSTR::null()) } {
            Ok(h) if !h.is_invalid() => {
                let w = Hwnd::from_raw(h);
                if w.process_id() == Some(pid) && w.is_visible() {
                    out.push(w);
                }
                after = Some(h);
            }
            _ => break,
        }
    }
    out
}

/// Ends an Explorer that has nothing left on the screen and is not the shell: whether it
/// did. One that ended by itself is gone already.
pub fn end_idle(pid: u32) -> bool {
    let explorer =
        crate::process::image_path(pid).is_ok_and(|e| e.to_lowercase().ends_with(r"\explorer.exe"));
    let shell = crate::taskbar::primary().and_then(Hwnd::process_id) == Some(pid);
    explorer && !shell && visible_of(pid).is_empty() && crate::procs::terminate(pid).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_windows_are_not_explorers() {
        assert!(!end_idle(std::process::id()));
        for w in visible_of(std::process::id()) {
            assert!(!is_one(w));
        }
    }
}
