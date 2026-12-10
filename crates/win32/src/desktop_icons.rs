//! Where Explorer's desktop has its icons, so CrowShell's desktop can have them in the same
//! places. Read only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifolderview2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/exdisp/nn-exdisp-ishellwindows>
//! - <https://devblogs.microsoft.com/oldnewthing/20130318-00/?p=4933> (finding the desktop's
//!   view through `IShellWindows`)

use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, IServiceProvider,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    FOLDERVIEWMODE, FWF_AUTOARRANGE, FWF_SNAPTOGRID, IFolderView2, IShellBrowser, IShellItem,
    IShellWindows, SID_STopLevelBrowser, SIGDN_DESKTOPABSOLUTEPARSING, SVGIO_ALLVIEW, SWC_DESKTOP,
    SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::core::Interface;

/// The desktop's icons, in pixels from the top left of all displays together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Size of an icon.
    pub icon: i32,
    /// From one icon to the next, across and down.
    pub spacing: (i32, i32),
    pub auto_arrange: bool,
    pub snap_to_grid: bool,
    /// What each icon is (a path, or `::{...}` for Recycle Bin and the like) and where.
    pub items: Vec<(String, (i32, i32))>,
}

/// Asks Explorer. Needs a single-threaded COM apartment, on a worker thread (Explorer can
/// take its time).
pub fn read_explorer() -> crate::Result<Layout> {
    // SAFETY: COM is initialized on this thread; every interface is released on drop, every
    // out-pointer outlives its call, and each item id list is freed once.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let desktop = VARIANT::from(0i32); // CSIDL_DESKTOP
        let none = VARIANT::default();
        let mut hwnd = 0;
        let found =
            windows.FindWindowSW(&desktop, &none, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
        let browser: IShellBrowser = found
            .cast::<IServiceProvider>()?
            .QueryService(&SID_STopLevelBrowser)?;
        let view: IFolderView2 = browser.QueryActiveShellView()?.cast()?;
        let (mut mode, mut icon) = (FOLDERVIEWMODE::default(), 0);
        view.GetViewModeAndIconSize(&mut mode, &mut icon)?;
        let mut spacing = POINT::default();
        view.GetSpacing(&mut spacing)?;
        let flags = view.GetCurrentFolderFlags()?;
        let mut items = Vec::new();
        for i in 0..view.ItemCount(SVGIO_ALLVIEW)? {
            let Ok(item) = view.GetItem::<IShellItem>(i) else {
                continue;
            };
            let Some(path) = crate::shell::display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING) else {
                continue;
            };
            let pidl = view.Item(i)?;
            let at = view.GetItemPosition(pidl);
            CoTaskMemFree(Some(pidl as *const core::ffi::c_void));
            if let Ok(p) = at {
                items.push((path, (p.x, p.y)));
            }
        }
        Ok(Layout {
            icon,
            spacing: (spacing.x, spacing.y),
            auto_arrange: flags & FWF_AUTOARRANGE.0 as u32 != 0,
            snap_to_grid: flags & FWF_SNAPTOGRID.0 as u32 != 0,
            items,
        })
    }
}

#[cfg(test)]
mod tests {
    /// Prints the geometry and how many icons there are; not their names.
    #[test]
    #[ignore = "asks this machine's Explorer"]
    fn reads_explorers_desktop() {
        let _com = crate::com::init_sta();
        let l = super::read_explorer().unwrap();
        println!(
            "icon {}, spacing {:?}, auto arrange {}, grid {}, {} icons, {} of them not files",
            l.icon,
            l.spacing,
            l.auto_arrange,
            l.snap_to_grid,
            l.items.len(),
            l.items.iter().filter(|i| i.0.starts_with("::")).count()
        );
        let mut at: Vec<_> = l.items.iter().map(|i| i.1).collect();
        at.sort();
        println!("{at:?}");
        for (p, _) in l.items.iter().filter(|i| i.0.starts_with("::")) {
            println!("{p}");
        }
    }
}
