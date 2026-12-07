//! The user's session: display name, lock, sign out, sleep, restart, shut down (the Start
//! menu's power actions). Restart and shut down use `InitiateShutdownW` without forcing apps
//! to close, so apps can still ask to save; shut down uses hybrid shutdown (fast startup), as
//! the stock Start menu does.
//!
//! Microsoft Learn: `GetUserNameExW`, `LockWorkStation`, `ExitWindowsEx`, `SetSuspendState`,
//! `InitiateShutdownW`, "How to Shut Down the System" (enabling `SeShutdownPrivilege`, which a
//! standard user already holds disabled; nothing is elevated).

use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_LOGOFF, ExitWindowsEx, InitiateShutdownW, LockWorkStation, SHTDN_REASON_FLAG_PLANNED,
    SHTDN_REASON_MAJOR_OTHER, SHUTDOWN_HYBRID, SHUTDOWN_POWEROFF, SHUTDOWN_RESTART,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PCWSTR;

/// The user's display name ("Jane Doe"), falling back to the account name.
pub fn display_name() -> String {
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units; on success `len` is the length without terminator.
    let ok = unsafe {
        GetUserNameExW(
            NameDisplay,
            Some(windows::core::PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if ok != 0 && len > 0 {
        return String::from_utf16_lossy(&buf[..len as usize]);
    }
    std::env::var("USERNAME").unwrap_or_default()
}

pub fn lock() -> crate::Result<()> {
    // SAFETY: no arguments.
    unsafe { LockWorkStation() }
}

pub fn sign_out() -> crate::Result<()> {
    // SAFETY: plain flags; apps get the usual chance to end the session.
    unsafe {
        ExitWindowsEx(
            EWX_LOGOFF,
            SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
        )
    }
}

pub fn sleep() -> crate::Result<()> {
    enable_shutdown_privilege()?;
    // SAFETY: plain flags: sleep (not hibernate), not forced, wake events enabled.
    if unsafe { SetSuspendState(0, 0, 0) } == 0 {
        return Err(crate::Error::from_thread());
    }
    Ok(())
}

pub fn restart() -> crate::Result<()> {
    shutdown(SHUTDOWN_RESTART.0)
}

pub fn shut_down() -> crate::Result<()> {
    shutdown(SHUTDOWN_POWEROFF.0 | SHUTDOWN_HYBRID.0)
}

fn shutdown(flags: u32) -> crate::Result<()> {
    enable_shutdown_privilege()?;
    // SAFETY: null machine and message (this computer, no message); no grace period.
    let r = unsafe {
        InitiateShutdownW(
            PCWSTR::null(),
            PCWSTR::null(),
            0,
            windows::Win32::System::Shutdown::SHUTDOWN_FLAGS(flags),
            SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED,
        )
    };
    if r != 0 {
        // HRESULT_FROM_WIN32: severity 1, FACILITY_WIN32 (7).
        return Err(windows::core::HRESULT::from_components(1, 7, r & 0xFFFF).into());
    }
    Ok(())
}

/// Enables `SeShutdownPrivilege` in our own token (held but disabled by default).
fn enable_shutdown_privilege() -> crate::Result<()> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of the current process; `token` is closed below.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )?
    };
    let mut luid = LUID::default();
    // SAFETY: well-known privilege name constant; `luid` outlives the call.
    let result = unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid) }
        .and_then(|_| {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            // SAFETY: `tp` outlives the call; no previous state is requested.
            unsafe { AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None) }
        });
    // SAFETY: closes the token opened above.
    let _ = unsafe { CloseHandle(token) };
    result
}
