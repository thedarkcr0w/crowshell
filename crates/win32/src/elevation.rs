//! Whether this process has administrator rights, and errors that say it lacks them.

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ELEVATION_REQUIRED, ERROR_PRIVILEGE_NOT_HELD, HANDLE,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// This process runs with administrator rights.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-token_elevation>
pub fn elevated() -> bool {
    let mut token = HANDLE::default();
    let mut info = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY: our own process; `info` has the size passed; the token opened here is closed
    // here.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let r = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut info).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        r.is_ok() && info.TokenIsElevated != 0
    }
}

/// The error says that administrator rights are missing.
pub fn denied(e: &crate::Error) -> bool {
    [
        ERROR_ACCESS_DENIED,
        ERROR_ELEVATION_REQUIRED,
        ERROR_PRIVILEGE_NOT_HELD,
    ]
    .iter()
    .any(|w| e.code() == w.to_hresult())
}
