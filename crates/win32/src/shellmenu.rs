//! The shell's own context menu for files and folders: every command Explorer's right-click
//! menu has, including the ones apps add (7-Zip, "Open with Code", Git, antivirus scans).
//!
//! [`items`] asks the items' context menu handler (`IContextMenu`, as Explorer gets it) to fill
//! a menu that is never shown, and reads its commands (submenus flattened as
//! "Parent: Item"). [`invoke`] builds the same menu again and runs the chosen command by its
//! id. Nothing here shows a menu or runs a modal loop of ours, but handlers run their own
//! code (some open dialogs), so call both on a worker thread with a COM apartment, never in a
//! window handler. The two calls must get the same paths for the ids to match.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icontextmenu-querycontextmenu>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icontextmenu-invokecommand>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icontextmenu2-handlemenumsg>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getmenuiteminfow>

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, IContextMenu, IContextMenu2,
    SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemInfoW, HMENU, MENUITEMINFOW,
    MFS_DISABLED, MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING,
    MIIM_SUBMENU, SW_SHOWNORMAL, WM_INITMENUPOPUP,
};
use windows::core::{Interface, PCSTR, PCWSTR, PWSTR};

/// The first command id handed to the handler; ids run up from here.
const FIRST: u32 = 1;
const LAST: u32 = 0x7FFF;
/// At most this many commands are read (a menu taller than the screen helps nobody).
const MAX_ITEMS: usize = 40;

/// One command of the shell menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Pass to [`invoke`].
    pub id: u32,
    pub label: String,
}

/// A menu label without its access-key ampersands and keyboard hint ("&Open\tEnter" is
/// "Open"; "&&" stays one "&"). Pure; unit tested.
pub fn clean_label(raw: &str) -> String {
    let text = raw.split('\t').next().unwrap_or("");
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// The items' context menu handler and a menu it filled. Freed on drop.
struct Built {
    menu: IContextMenu,
    hmenu: HMENU,
    pidls: Vec<*mut ITEMIDLIST>,
}

impl Drop for Built {
    fn drop(&mut self) {
        // SAFETY: the menu was created by CreatePopupMenu and each ID list came from
        // SHParseDisplayName; each is freed once.
        unsafe {
            let _ = DestroyMenu(self.hmenu);
            for p in &self.pidls {
                CoTaskMemFree(Some(*p as *const core::ffi::c_void));
            }
        }
    }
}

fn build(paths: &[std::path::PathBuf]) -> crate::Result<Built> {
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    for p in paths {
        let w = crate::wide(&p.to_string_lossy());
        let mut pidl: *mut ITEMIDLIST = core::ptr::null_mut();
        // SAFETY: NUL-terminated path; the ID list is ours (freed by `Built`).
        if unsafe { SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None) }.is_ok()
            && !pidl.is_null()
        {
            pidls.push(pidl);
        }
    }
    // SAFETY: COM is initialized on this thread; the ID lists are valid while `Built` lives;
    // interfaces are released on drop; the popup menu is never shown.
    unsafe {
        let hmenu = CreatePopupMenu()?;
        let built = Built {
            menu: {
                if pidls.is_empty() {
                    let _ = DestroyMenu(hmenu);
                    return Err(crate::Error::empty());
                }
                let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
                let items = match SHCreateShellItemArrayFromIDLists(&list) {
                    Ok(i) => i,
                    Err(e) => {
                        let _ = DestroyMenu(hmenu);
                        for p in &pidls {
                            CoTaskMemFree(Some(*p as *const core::ffi::c_void));
                        }
                        return Err(e);
                    }
                };
                match items.BindToHandler(None, &BHID_SFUIObject) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = DestroyMenu(hmenu);
                        for p in &pidls {
                            CoTaskMemFree(Some(*p as *const core::ffi::c_void));
                        }
                        return Err(e);
                    }
                }
            },
            hmenu,
            pidls,
        };
        built
            .menu
            .QueryContextMenu(built.hmenu, 0, FIRST, LAST, CMF_NORMAL)
            .ok()?;
        Ok(built)
    }
}

/// Reads one menu level into `out`, submenus as "Parent: Item". Only one level of
/// submenus is flattened: deeper ones (7-Zip's checksum list) would bury the useful commands.
fn read_menu(
    menu2: Option<&IContextMenu2>,
    hmenu: HMENU,
    prefix: &str,
    out: &mut Vec<Item>,
    depth: u32,
) {
    // SAFETY: `hmenu` is a live menu filled by the handler; each item's text is read into a
    // buffer whose length is passed with it.
    let n = unsafe { GetMenuItemCount(Some(hmenu)) };
    for i in 0..n.max(0) as u32 {
        if out.len() >= MAX_ITEMS {
            return;
        }
        let mut buf = [0u16; 260];
        let mut mii = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU,
            dwTypeData: PWSTR(buf.as_mut_ptr()),
            cch: buf.len() as u32,
            ..Default::default()
        };
        // SAFETY: as above.
        if unsafe { GetMenuItemInfoW(hmenu, i, true, &mut mii) }.is_err() {
            continue;
        }
        if mii.fType.0 & (MFT_SEPARATOR.0 | MFT_OWNERDRAW.0) != 0
            || mii.fState.0 & MFS_DISABLED.0 != 0
        {
            continue;
        }
        let n = (mii.cch as usize).min(buf.len());
        let label = clean_label(&String::from_utf16_lossy(&buf[..n]));
        if label.is_empty() {
            continue;
        }
        let full = if prefix.is_empty() {
            label
        } else {
            format!("{prefix}: {label}")
        };
        if !mii.hSubMenu.is_invalid() {
            if depth >= 1 {
                continue;
            }
            // Some handlers fill a submenu only when it is about to open.
            if let Some(m2) = menu2 {
                // SAFETY: the documented message for a submenu about to open; the menu stays
                // valid for the call.
                let _ = unsafe {
                    m2.HandleMenuMsg(
                        WM_INITMENUPOPUP,
                        WPARAM(mii.hSubMenu.0 as usize),
                        LPARAM(i as isize),
                    )
                };
            }
            read_menu(menu2, mii.hSubMenu, &full, out, depth + 1);
        } else if (FIRST..=LAST).contains(&mii.wID) {
            out.push(Item {
                id: mii.wID,
                label: full,
            });
        }
    }
}

/// The shell menu's commands for `paths` (files or folders in one folder).
pub fn items(paths: &[std::path::PathBuf]) -> crate::Result<Vec<Item>> {
    let built = build(paths)?;
    let menu2: Option<IContextMenu2> = built.menu.cast().ok();
    let mut out = Vec::new();
    read_menu(menu2.as_ref(), built.hmenu, "", &mut out, 0);
    Ok(out)
}

/// Runs command `id` (from [`items`] for the same paths). Handlers may show their own
/// windows, owned by `owner`.
pub fn invoke(
    owner: Option<crate::Hwnd>,
    paths: &[std::path::PathBuf],
    id: u32,
) -> crate::Result<()> {
    let built = build(paths)?;
    if let Some(m2) = built.menu.cast::<IContextMenu2>().ok().as_ref() {
        // Let handlers that fill submenus lazily do so, so the ids exist again.
        let mut ignored = Vec::new();
        read_menu(Some(m2), built.hmenu, "", &mut ignored, 0);
    }
    let info = CMINVOKECOMMANDINFO {
        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
        hwnd: owner.map(|h| h.raw()).unwrap_or_default(),
        // MAKEINTRESOURCE: the command's offset from the first id, in the pointer.
        lpVerb: PCSTR((id - FIRST) as usize as *const u8),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is complete; the verb is an id offset, not a pointer the handler reads
    // as a string (documented MAKEINTRESOURCE use).
    unsafe { built.menu.InvokeCommand(&info) }
}

#[cfg(test)]
mod tests {
    use super::clean_label;

    #[test]
    fn labels_lose_access_keys_and_hints() {
        assert_eq!(clean_label("&Open"), "Open");
        assert_eq!(clean_label("Open &with Code\tCtrl+O"), "Open with Code");
        assert_eq!(clean_label("Tom && Jerry"), "Tom & Jerry");
        assert_eq!(clean_label("  "), "");
    }

    /// Reads the shell menu of a real folder (machine dependent; shows nothing, runs nothing).
    #[test]
    #[ignore]
    fn reads_a_shell_menu() {
        let _com = crate::com::init_sta().unwrap();
        let p = std::env::temp_dir();
        for it in super::items(&[p]).unwrap() {
            println!("{:>4}  {}", it.id, it.label);
        }
    }
}
