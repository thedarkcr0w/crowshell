//! The Recycle Bin: what is in it, and restoring, deleting or emptying, through the shell's own
//! Recycle Bin folder (the same one File Explorer shows).
//!
//! Items come from `FOLDERID_RecycleBinFolder`, with where they were deleted from and when
//! (`PSGUID_DISPLACED`: `PID_DISPLACED_FROM`, `PID_DISPLACED_DATE`). Restoring and deleting
//! invoke the items' own "undelete" and "delete" verbs (their context menu handler), so the
//! Recycle Bin's bookkeeping stays right; emptying is `SHEmptyRecycleBinW`. These may show the
//! shell's confirmation and progress windows and run their own message loop, so call them on a
//! worker thread with a COM apartment, never in a window handler.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid> (FOLDERID_RecycleBinFolder)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitem2-getstring>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icontextmenu-invokecommand>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shemptyrecyclebinw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shqueryrecyclebinw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-shgetidlistfromobject>

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemServices::SFGAO_FOLDER;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, FOLDERID_RecycleBinFolder,
    IContextMenu, IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT, PID_DISPLACED_DATE,
    PID_DISPLACED_FROM, PSGUID_DISPLACED, SEE_MASK_FLAG_NO_UI, SHCreateShellItemArrayFromIDLists,
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHEmptyRecycleBinW, SHGetIDListFromObject,
    SHGetKnownFolderItem, SHQUERYRBINFO, SHQueryRecycleBinW, SIGDN_DESKTOPABSOLUTEPARSING,
    SIGDN_NORMALDISPLAY,
};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, SW_SHOWNORMAL};
use windows::core::{Interface, PCSTR, PCWSTR};

/// One item in the Recycle Bin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recycled {
    /// The name it had before it was deleted.
    pub name: String,
    /// The shell's parsing name for it: pass to [`restore`] and [`delete`].
    pub parsing: String,
    /// The folder it was deleted from.
    pub from: Option<String>,
    /// When it was deleted (FILETIME, UTC).
    pub deleted: Option<i64>,
    pub size: Option<u64>,
    pub is_dir: bool,
}

impl Recycled {
    /// The name of its file. [`name`](Self::name) is how Windows shows it, which may be
    /// without its extension (a shortcut's never has it); what it is called in the Recycle
    /// Bin has the same one.
    pub fn file(&self) -> String {
        let ext = std::path::Path::new(&self.parsing).extension();
        match ext.map(|e| format!(".{}", e.to_string_lossy())) {
            Some(e) if !self.name.to_lowercase().ends_with(&e.to_lowercase()) => {
                format!("{}{e}", self.name)
            }
            _ => self.name.clone(),
        }
    }
}

fn string_prop(item: &IShellItem2, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: live item; the string is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let p = item.GetString(key).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s.filter(|s| !s.is_empty())
    }
}

/// What is in the Recycle Bin (every drive's), in the shell's order.
pub fn list() -> crate::Result<Vec<Recycled>> {
    use windows::Win32::Storage::EnhancedStorage::PKEY_Size;
    let from_key = PROPERTYKEY {
        fmtid: PSGUID_DISPLACED,
        pid: PID_DISPLACED_FROM,
    };
    let date_key = PROPERTYKEY {
        fmtid: PSGUID_DISPLACED,
        pid: PID_DISPLACED_DATE,
    };
    let mut out = Vec::new();
    // SAFETY: COM is initialized on this thread (documented requirement); every interface is
    // released on drop.
    unsafe {
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else { break };
            let (Some(name), Some(parsing)) = (
                crate::shell::display_name(&item, SIGDN_NORMALDISPLAY),
                crate::shell::display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING),
            ) else {
                continue;
            };
            let is_dir = item
                .GetAttributes(SFGAO_FOLDER)
                .is_ok_and(|a| a.0 & SFGAO_FOLDER.0 != 0);
            let item2: Option<IShellItem2> = item.cast().ok();
            let (from, deleted, size) = match &item2 {
                Some(i2) => (
                    string_prop(i2, &from_key),
                    i2.GetFileTime(&date_key)
                        .ok()
                        .map(|t| ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64),
                    if is_dir {
                        None
                    } else {
                        i2.GetUInt32(&PKEY_Size).ok().map(u64::from).or_else(|| {
                            // Sizes over 4 GB do not fit a UINT32: read the PROPVARIANT.
                            i2.GetProperty(&PKEY_Size)
                                .ok()
                                .and_then(|v| u64::try_from(&v).ok())
                        })
                    },
                ),
                None => (None, None, None),
            };
            // The display name is the whole original path: keep the name.
            let name = name.rsplit('\\').next().unwrap_or(&name).to_string();
            out.push(Recycled {
                name,
                parsing,
                from,
                deleted,
                size,
                is_dir,
            });
        }
    }
    Ok(out)
}

/// (items, bytes) in the Recycle Bin of every drive.
pub fn totals() -> Option<(u64, u64)> {
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` has its size set; a null root means every drive.
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.ok()?;
    Some((info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64))
}

/// Runs a verb ("undelete", "delete") on Recycle Bin items through their context menu handler.
fn invoke(
    owner: Option<crate::Hwnd>,
    parsing: &[String],
    verb: &'static [u8],
    quiet: bool,
) -> crate::Result<()> {
    debug_assert_eq!(verb.last(), Some(&0));
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    // The items as the Recycle Bin has them: their parsing names are where they lie on the
    // disk ("C:\$Recycle.Bin\<sid>\$R..."), and parsed again they would be plain files,
    // whose menu has no "undelete".
    let found = in_the_bin(parsing, &mut pidls);
    let result = (|| {
        found?;
        if pidls.is_empty() {
            return Err(crate::Error::empty());
        }
        let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
        // SAFETY: the ID lists are valid for the calls; interfaces are released on drop; the
        // popup menu is destroyed on every path. QueryContextMenu fills the (never shown) menu
        // so the handler knows its verbs; InvokeCommand then runs the verb by name.
        unsafe {
            let items = SHCreateShellItemArrayFromIDLists(&list)?;
            let menu: IContextMenu = items.BindToHandler(None, &BHID_SFUIObject)?;
            let hmenu = CreatePopupMenu()?;
            let r = (|| {
                menu.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL)
                    .ok()?;
                let info = CMINVOKECOMMANDINFO {
                    cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                    // CMIC_MASK_FLAG_NO_UI, which is this one.
                    fMask: if quiet { SEE_MASK_FLAG_NO_UI } else { 0 },
                    hwnd: owner.map(|h| h.raw()).unwrap_or_default(),
                    lpVerb: PCSTR(verb.as_ptr()),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                menu.InvokeCommand(&info)
            })();
            let _ = DestroyMenu(hmenu);
            r
        }
    })();
    for p in pidls {
        // SAFETY: each ID list came from SHGetIDListFromObject and is freed once.
        unsafe { CoTaskMemFree(Some(p as *const core::ffi::c_void)) };
    }
    result
}

/// Adds to `pidls` the ID lists, through the Recycle Bin folder, of its items whose parsing
/// names (as [`list`] gives them) are in `parsing`. The caller frees them.
fn in_the_bin(parsing: &[String], pidls: &mut Vec<*mut ITEMIDLIST>) -> crate::Result<()> {
    let wanted: std::collections::HashSet<String> =
        parsing.iter().map(|p| p.to_lowercase()).collect();
    // SAFETY: COM is initialized on this thread (documented requirement); every interface is
    // released on drop; each ID list is CoTaskMemAlloc'd by the shell and handed to the caller.
    unsafe {
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
        while pidls.len() < wanted.len() {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else { break };
            let named = crate::shell::display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING);
            if named.is_some_and(|n| wanted.contains(&n.to_lowercase()))
                && let Ok(pidl) = SHGetIDListFromObject(&item)
                && !pidl.is_null()
            {
                pidls.push(pidl);
            }
        }
    }
    Ok(())
}

/// Puts items back where they were deleted from (Windows asks if a name is taken there).
pub fn restore(owner: Option<crate::Hwnd>, parsing: &[String]) -> crate::Result<()> {
    invoke(owner, parsing, b"undelete\0", false)
}

/// Deletes items for good, after Windows' own confirmation.
pub fn delete(owner: Option<crate::Hwnd>, parsing: &[String]) -> crate::Result<()> {
    invoke(owner, parsing, b"delete\0", false)
}

/// The same without asking: for who has asked already.
pub fn delete_quietly(parsing: &[String]) -> crate::Result<()> {
    invoke(None, parsing, b"delete\0", true)
}

/// Empties the Recycle Bin of every drive without asking: for who has asked already.
pub fn empty_quietly() -> crate::Result<()> {
    let flags = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI;
    // SAFETY: a null root empties every drive's Recycle Bin.
    unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), flags) }
}

/// Empties the Recycle Bin of every drive, after Windows' own confirmation.
pub fn empty(owner: Option<crate::Hwnd>) -> crate::Result<()> {
    // SAFETY: a null root empties every drive's Recycle Bin; flags 0 keep the confirmation,
    // progress and sound.
    unsafe { SHEmptyRecycleBinW(owner.map(|h| h.raw()), PCWSTR::null(), 0) }
}

/// Empties the Recycle Bin of every drive without asking: for when the caller has asked.
pub fn empty_confirmed(owner: Option<crate::Hwnd>) -> crate::Result<()> {
    use windows::Win32::UI::Shell::SHERB_NOCONFIRMATION;
    // SAFETY: as in `empty`.
    unsafe { SHEmptyRecycleBinW(owner.map(|h| h.raw()), PCWSTR::null(), SHERB_NOCONFIRMATION) }
}

#[cfg(test)]
mod tests {
    /// With `CROWSHELL_TEST_RECYCLE` set: two files of the test's own go to the Recycle Bin;
    /// one is put back by its "undelete" verb, the other deleted for good by its "delete".
    /// Found again by the parsing names `list` gives, as Files does.
    #[test]
    fn restores_and_deletes_what_it_listed() {
        if std::env::var_os("CROWSHELL_TEST_RECYCLE").is_none() {
            return;
        }
        let _com = crate::com::init_sta().unwrap();
        let d = std::env::temp_dir().join(format!("crow-recycle-verbs-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (back, gone) = (d.join("crow back.txt"), d.join("crow gone.txt"));
        for f in [&back, &gone] {
            std::fs::write(f, "x").unwrap();
        }
        crate::copying::recycle(&[back.clone(), gone.clone()], false).unwrap();
        assert!(!back.exists() && !gone.exists());
        // By the folder's name: the temporary folder may be named in 8.3 form ("ADMINI~1"),
        // which the Recycle Bin writes out whole.
        let here = d.file_name().unwrap().to_string_lossy().to_lowercase();
        let parsing = |name: &str| {
            super::list()
                .unwrap()
                .into_iter()
                .find(|r| {
                    r.file() == name
                        && r.from
                            .as_ref()
                            .is_some_and(|f| f.to_lowercase().ends_with(&here))
                })
                .map(|r| r.parsing)
        };
        let gone_parsing = parsing("crow gone.txt").unwrap();
        super::restore(None, &[parsing("crow back.txt").unwrap()]).unwrap();
        assert!(back.exists());
        super::delete_quietly(std::slice::from_ref(&gone_parsing)).unwrap();
        assert!(!gone.exists() && parsing("crow gone.txt").is_none());
        assert!(!std::path::Path::new(&gone_parsing).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Lists the real Recycle Bin (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn lists_the_recycle_bin() {
        let _com = crate::com::init_sta().unwrap();
        let items = super::list().unwrap();
        println!("{} items, totals {:?}", items.len(), super::totals());
        for r in items.iter().take(5) {
            println!(
                "  {} from {:?} at {:?}, {:?} bytes, dir {}  <- {}",
                r.name, r.from, r.deleted, r.size, r.is_dir, r.parsing
            );
        }
    }
}
