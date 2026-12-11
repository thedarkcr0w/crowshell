//! Which app a window or program is to Windows (its application user model ID), and the
//! documents that app opened lately, as Windows' taskbar lists them.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/appids>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-iapplicationdocumentlists>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shgetpropertystoreforwindow>

use std::path::PathBuf;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchDisplayNameResource,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    ADLT_RECENT, ApplicationDocumentLists, FOLDERID_ProgramFilesX64, FOLDERID_ProgramFilesX86,
    FOLDERID_System, FOLDERID_SystemX86, FOLDERID_Windows, IApplicationDocumentLists, IShellItem,
    KF_FLAG_DEFAULT, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows::core::PCWSTR;

use crate::{Hwnd, wide};

/// The id an app gave this window itself, if it did. Needs COM on this thread.
pub fn of_window(h: Hwnd) -> Option<String> {
    property(h, &PKEY_AppUserModel_ID)
}

/// What the app calls itself on this window's button, if it said so. Needs COM on this
/// thread.
pub fn name_of_window(h: Hwnd) -> Option<String> {
    // "@file.dll,-1" would have to be looked up there.
    property(h, &PKEY_AppUserModel_RelaunchDisplayNameResource).filter(|n| !n.starts_with('@'))
}

fn property(h: Hwnd, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: the window handle is validated.
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(h.raw()) }.ok()?;
    value(&store, key)
}

/// The id that something says it has.
pub(crate) fn of_store(store: &IPropertyStore) -> Option<String> {
    value(store, &PKEY_AppUserModel_ID)
}

fn value(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: a live interface; the value is cleared and the string freed once.
    unsafe {
        let mut v = store.GetValue(key).ok()?;
        let s = PropVariantToStringAlloc(&v).ok().and_then(|p| {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
            s
        });
        let _ = PropVariantClear(&mut v);
        s.filter(|s| !s.is_empty())
    }
}

/// The id of a packaged (Store) app's process.
/// <https://learn.microsoft.com/en-us/windows/win32/api/appmodel/nf-appmodel-getapplicationusermodelid>
pub fn of_process(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
    use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    let mut buf = [0u16; 256];
    let mut n = buf.len() as u32;
    // SAFETY: the buffer holds `n` characters and outlives the call; the handle is closed.
    let r = unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let r = GetApplicationUserModelId(p, &mut n, Some(windows::core::PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(p);
        r
    };
    (r == ERROR_SUCCESS && n > 1).then(|| String::from_utf16_lossy(&buf[..n as usize - 1]))
}

/// The id Windows gives a program that gives itself none: its path, with the folders Windows
/// knows by a name replaced by it. (It is also what the Start menu lists the program as.)
pub fn of_program(path: &str) -> String {
    let folders = [
        FOLDERID_SystemX86,
        FOLDERID_System,
        FOLDERID_Windows,
        FOLDERID_ProgramFilesX64,
        FOLDERID_ProgramFilesX86,
    ];
    let known = folders.into_iter().filter_map(|id| {
        // SAFETY: the returned string is CoTaskMemAlloc'd, read once and freed once.
        let dir = unsafe {
            let p = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
            s?
        };
        Some((dir, format!("{{{id:?}}}")))
    });
    relative_to(path, known)
}

fn relative_to(path: &str, known: impl Iterator<Item = (String, String)>) -> String {
    for (dir, name) in known {
        let n = dir.len();
        if path.len() > n + 1
            && path.is_char_boundary(n)
            && path[..n].eq_ignore_ascii_case(&dir)
            && path[n..].starts_with('\\')
        {
            return format!("{name}{}", &path[n..]);
        }
    }
    path.to_string()
}

/// The files the app with this id opened lately, newest first; those that are gone are left
/// out. Reads the disk: not on a thread with a window. Needs COM on this thread.
pub fn documents(app_id: &str, max: u32) -> Vec<PathBuf> {
    let id = wide(app_id);
    // SAFETY: COM is initialized on this thread; the string outlives the calls; interfaces
    // are released on drop.
    let found = unsafe {
        let lists: IApplicationDocumentLists =
            match CoCreateInstance(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER) {
                Ok(l) => l,
                Err(_) => return Vec::new(),
            };
        if lists.SetAppID(PCWSTR(id.as_ptr())).is_err() {
            return Vec::new();
        }
        let Ok(items) = lists.GetList::<IObjectArray>(ADLT_RECENT, max) else {
            return Vec::new();
        };
        let n = items.GetCount().unwrap_or(0);
        (0..n)
            .filter_map(|i| items.GetAt::<IShellItem>(i).ok())
            .filter_map(|i| crate::shell::display_name(&i, SIGDN_FILESYSPATH))
            .map(PathBuf::from)
            .collect::<Vec<_>>()
    };
    found.into_iter().filter(|p| p.exists()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_named_by_the_folder_they_are_in() {
        let known = || {
            [
                (r"C:\Windows\System32".to_string(), "{S}".to_string()),
                (r"C:\Windows".to_string(), "{W}".to_string()),
            ]
            .into_iter()
        };
        assert_eq!(
            relative_to(r"c:\windows\system32\mspaint.exe", known()),
            r"{S}\mspaint.exe"
        );
        assert_eq!(
            relative_to(r"C:\Windows\notepad.exe", known()),
            r"{W}\notepad.exe"
        );
        assert_eq!(relative_to(r"D:\a.exe", known()), r"D:\a.exe");
        assert_eq!(
            relative_to(r"C:\WindowsOther\a.exe", known()),
            r"C:\WindowsOther\a.exe"
        );
        assert!(of_program(r"C:\Windows\explorer.exe").starts_with("{F38BF404-"));
    }
}
