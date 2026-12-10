//! Writing values of the registry, for the modules that keep a setting of Windows' there. Each
//! of them says which values it writes and where they are described.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regsetkeyvaluew>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regdeletekeyvaluew>

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_BINARY, REG_DWORD, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};
use windows::core::PCWSTR;

fn check(r: WIN32_ERROR) -> crate::Result<()> {
    match r {
        ERROR_SUCCESS => Ok(()),
        e => Err(e.to_hresult().into()),
    }
}

fn set(root: HKEY, sub: &str, name: &str, kind: u32, data: &[u8]) -> crate::Result<()> {
    let (sub, name) = (crate::wide(sub), crate::wide(name));
    // SAFETY: NUL-terminated names; the data and its length are passed together.
    check(unsafe {
        RegSetKeyValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(name.as_ptr()),
            kind,
            Some(data.as_ptr().cast()),
            data.len() as u32,
        )
    })
}

/// A number of the user's.
pub(crate) fn set_dword(sub: &str, name: &str, v: u32) -> crate::Result<()> {
    set(HKEY_CURRENT_USER, sub, name, REG_DWORD.0, &v.to_le_bytes())
}

/// A text of the user's.
pub(crate) fn set_text(sub: &str, name: &str, v: &str) -> crate::Result<()> {
    let data: Vec<u8> = crate::wide(v)
        .iter()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    set(HKEY_CURRENT_USER, sub, name, REG_SZ.0, &data)
}

pub(crate) fn set_binary(root: HKEY, sub: &str, name: &str, data: &[u8]) -> crate::Result<()> {
    set(root, sub, name, REG_BINARY.0, data)
}

/// Deletes a value of the user's; one that is not there is fine.
pub(crate) fn delete(sub: &str, name: &str) -> crate::Result<()> {
    let (sub, name) = (crate::wide(sub), crate::wide(name));
    // SAFETY: NUL-terminated names.
    match unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR(name.as_ptr()),
        )
    } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        r => check(r),
    }
}
