//! Apps that show a notification-area (tray) icon, while Explorer owns the tray.
//!
//! Windows 11 records every app that has shown a tray icon under
//! `HKCU\Control Panel\NotifyIconSettings\<id>` (`ExecutablePath`, which may start with a known
//! folder GUID; `InitialTooltip`; `IsPromoted`). Running executables from that list are the
//! tray apps of the session. This is read-only and never touches Explorer or another process's
//! memory (Lucent's approach, `src-tauri/src/win32/tray_icons.rs`). The key is not documented:
//! treat the result as best effort. Real tray icons and their menus need CrowShell to own the
//! tray (strict mode, review B2).

use std::collections::HashSet;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::core::{GUID, PCWSTR, PWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayApp {
    /// Full executable path.
    pub exe: String,
    /// The tooltip the app first showed (often its name).
    pub tooltip: String,
    /// Shown on the taskbar rather than in the overflow.
    pub promoted: bool,
}

fn reg_string(key: HKEY, sub: &[u16], name: PCWSTR) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: `sub` is NUL-terminated; `buf` holds `size` bytes; the type filter is REG_SZ.
    let r = unsafe {
        RegGetValueW(
            key,
            PCWSTR(sub.as_ptr()),
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (size as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

fn reg_dword(key: HKEY, sub: &[u16], name: PCWSTR) -> Option<u32> {
    let mut v = 0u32;
    let mut size = 4u32;
    // SAFETY: as above, for a REG_DWORD into a u32.
    let r = unsafe {
        RegGetValueW(
            key,
            PCWSTR(sub.as_ptr()),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then_some(v)
}

/// Expands a leading `{known folder GUID}` in a recorded path.
pub fn expand_known_folder(path: &str) -> String {
    let Some(rest) = path.strip_prefix('{') else {
        return path.to_string();
    };
    let Some((guid, tail)) = rest.split_once('}') else {
        return path.to_string();
    };
    let Ok(id) = GUID::try_from(guid) else {
        return path.to_string();
    };
    // SAFETY: the returned string is CoTaskMemAlloc'd, read once and freed once.
    let base = unsafe {
        match SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) {
            Ok(p) => {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
                s
            }
            Err(_) => None,
        }
    };
    match base {
        Some(b) => format!("{b}{tail}"),
        None => path.to_string(),
    }
}

/// Every app recorded as having shown a tray icon (running or not).
pub fn recorded() -> Vec<TrayApp> {
    let mut key = HKEY::default();
    // SAFETY: well-known root and a static subkey; the key is closed below.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Control Panel\NotifyIconSettings"),
            None,
            KEY_READ,
            &mut key,
        )
    } != ERROR_SUCCESS
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for i in 0.. {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` units; the class and time outputs are not requested.
        let r = unsafe {
            RegEnumKeyExW(
                key,
                i,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if r != ERROR_SUCCESS {
            break;
        }
        let sub: Vec<u16> = name[..len as usize]
            .iter()
            .copied()
            .chain(core::iter::once(0))
            .collect();
        let Some(path) = reg_string(key, &sub, w!("ExecutablePath")) else {
            continue;
        };
        let exe = expand_known_folder(&path);
        if !seen.insert(exe.to_lowercase()) {
            continue;
        }
        out.push(TrayApp {
            exe,
            tooltip: reg_string(key, &sub, w!("InitialTooltip")).unwrap_or_default(),
            promoted: reg_dword(key, &sub, w!("IsPromoted")) == Some(1),
        });
    }
    // SAFETY: closes the key opened above.
    let _ = unsafe { RegCloseKey(key) };
    out
}

/// Recorded tray apps whose executable is running now, excluding Explorer and this process.
pub fn running() -> Vec<TrayApp> {
    let own = crate::process::image_path(crate::process::current_pid())
        .unwrap_or_default()
        .to_lowercase();
    let live: HashSet<String> = crate::procs::snapshot()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| crate::process::image_path(e.pid).ok())
        .map(|p| p.to_lowercase())
        .collect();
    recorded()
        .into_iter()
        .filter(|a| {
            let l = a.exe.to_lowercase();
            live.contains(&l) && l != own && !l.ends_with(r"\explorer.exe")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_known_folder_prefixes() {
        let _com = crate::com::init_sta();
        // FOLDERID_System.
        let p = expand_known_folder(r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\notepad.exe");
        assert!(p.to_lowercase().ends_with(r"system32\notepad.exe"), "{p}");
        assert_eq!(expand_known_folder(r"C:\x.exe"), r"C:\x.exe");
    }

    /// Lists the real tray apps (machine dependent): `cargo test -p crow-win32 -- --ignored`.
    #[test]
    #[ignore]
    fn lists_running_tray_apps() {
        let _com = crate::com::init_sta();
        for a in running() {
            println!("{} | {} | promoted={}", a.exe, a.tooltip, a.promoted);
        }
    }
}
