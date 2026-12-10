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

/// Tells a window when the session is locked and unlocked, until dropped ([`locked`]).
/// <https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsregistersessionnotification>
pub struct LockWatch(crate::Hwnd);

impl LockWatch {
    pub fn start(win: crate::Win) -> crate::Result<Self> {
        use windows::Win32::System::RemoteDesktop::{
            NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
        };
        // SAFETY: our own window; unregistered once, on drop.
        unsafe { WTSRegisterSessionNotification(win.hwnd().raw(), NOTIFY_FOR_THIS_SESSION) }?;
        Ok(Self(win.hwnd()))
    }
}

impl Drop for LockWatch {
    fn drop(&mut self) {
        use windows::Win32::System::RemoteDesktop::WTSUnRegisterSessionNotification;
        // SAFETY: the registration made in `start`, ended once.
        let _ = unsafe { WTSUnRegisterSessionNotification(self.0.raw()) };
    }
}

/// Whether a message says that the session was locked (or unlocked).
/// <https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change>
pub fn locked(m: &crate::Msg) -> Option<bool> {
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    };
    match m.wparam as u32 {
        _ if m.id != WM_WTSSESSION_CHANGE => None,
        WTS_SESSION_LOCK => Some(true),
        WTS_SESSION_UNLOCK => Some(false),
        _ => None,
    }
}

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

/// Leaves everything running and shows the sign-in screen, for somebody else.
/// <https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsdisconnectsession>
pub fn switch_user() -> crate::Result<()> {
    use windows::Win32::System::RemoteDesktop::{WTS_CURRENT_SESSION, WTSDisconnectSession};
    // SAFETY: plain values: this PC, this session, without waiting.
    unsafe { WTSDisconnectSession(None, WTS_CURRENT_SESSION, false) }
}

pub fn sleep() -> crate::Result<()> {
    suspend(false)
}

pub fn hibernate() -> crate::Result<()> {
    suspend(true)
}

fn suspend(hibernate: bool) -> crate::Result<()> {
    enable_shutdown_privilege()?;
    // SAFETY: plain flags: sleep or hibernate, not forced, wake events enabled.
    if unsafe { SetSuspendState(hibernate as u8, 0, 0) } == 0 {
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

/// This process's logon session (the token's `AuthenticationId`): unique for each sign-in, so
/// "once per sign-in" work can tell a new sign-in from a restart within the same one.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-token_statistics>
pub fn logon_id() -> Option<u64> {
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics,
    };
    let mut token = HANDLE::default();
    let mut stats = TOKEN_STATISTICS::default();
    let mut len = 0u32;
    // SAFETY: the token handle is ours and closed once; `stats` has room for the class asked.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let r = GetTokenInformation(
            token,
            TokenStatistics,
            Some((&mut stats as *mut TOKEN_STATISTICS).cast()),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        r.ok()?;
    }
    let id: LUID = stats.AuthenticationId;
    Some(((id.HighPart as u32 as u64) << 32) | id.LowPart as u64)
}

/// How long ago the user signed in.
/// <https://learn.microsoft.com/en-us/windows/win32/api/ntsecapi/nf-ntsecapi-lsagetlogonsessiondata>
pub fn signed_in_for() -> Option<std::time::Duration> {
    use windows::Win32::Security::Authentication::Identity::{
        LsaFreeReturnBuffer, LsaGetLogonSessionData,
    };
    use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    let id = logon_id()?;
    let luid = LUID {
        LowPart: id as u32,
        HighPart: (id >> 32) as i32,
    };
    let mut data = core::ptr::null_mut();
    // SAFETY: out-pointer outlives the call; on success the structure is read once and freed
    // once with the function documented for it.
    let start = unsafe {
        if LsaGetLogonSessionData(&luid, &mut data).is_err() || data.is_null() {
            return None;
        }
        let t = (*data).LogonTime;
        let _ = LsaFreeReturnBuffer(data as *const _);
        t
    };
    // SAFETY: a plain query.
    let now = unsafe { GetSystemTimeAsFileTime() };
    let now = (i64::from(now.dwHighDateTime) << 32) | i64::from(now.dwLowDateTime);
    Some(std::time::Duration::from_nanos(
        (now - start).max(0) as u64 * 100,
    ))
}

/// The Remote Desktop session a process runs in (`None` when it can't be read).
/// <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-processidtosessionid>
pub fn process_session(pid: u32) -> Option<u32> {
    let mut s = 0u32;
    // SAFETY: an out-parameter local.
    unsafe { windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(pid, &mut s) }.ok()?;
    Some(s)
}

/// The user is signing out, or the PC shuts down: programs are ended one after the other, and
/// new ones fail to start.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetrics>
/// (`SM_SHUTTINGDOWN`)
pub fn ending() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    // SAFETY: a plain query.
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Whether it is the user's desktop that gets the keys: not Windows' welcome, the lock screen
/// or a question of UAC's, which have one of their own ("Winlogon").
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-openinputdesktop>
/// <https://learn.microsoft.com/en-us/windows/win32/winstation/desktops>
pub fn on_screen() -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
        OpenInputDesktop, UOI_NAME,
    };
    let mut name = [0u16; 64];
    // SAFETY: plain values; the buffer holds the size passed and outlives the call; the
    // handle is closed once.
    let read = unsafe {
        let Ok(d) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else {
            return false; // Windows' own
        };
        let read = GetUserObjectInformationW(
            HANDLE(d.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        );
        let _ = CloseDesktop(d);
        read
    };
    let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    read.is_ok() && !String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("Winlogon")
}

/// Whether Explorer (`explorer.exe`) runs in this session: when it does, it is the shell and
/// starts the startup apps itself.
pub fn explorer_running() -> bool {
    let me = process_session(std::process::id());
    crate::procs::snapshot().is_ok_and(|v| {
        v.iter()
            .any(|p| p.exe.eq_ignore_ascii_case("explorer.exe") && process_session(p.pid) == me)
    })
}

#[cfg(test)]
mod tests {
    /// Reads only. (The screen may be locked while tests run.)
    #[test]
    fn nobody_signs_out_meanwhile() {
        assert!(!super::ending());
        println!("on screen: {}", super::on_screen());
    }

    /// Reads this session's logon id and whether Explorer runs (changes nothing).
    #[test]
    #[ignore]
    fn reads_session() {
        println!(
            "logon {:?}, explorer running: {}",
            super::logon_id(),
            super::explorer_running()
        );
        assert!(super::logon_id().is_some());
    }
}
