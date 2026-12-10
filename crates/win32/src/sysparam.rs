//! Setting system parameters without waiting for other apps. `SPIF_SENDCHANGE` sends
//! `WM_SETTINGCHANGE` to every window and waits for each of them: one app that does not answer
//! (a suspended Settings window, for one) then blocks the caller for good. Here the
//! parameter is set first and the windows are told without waiting.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendnotifymessagew>

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_ACTION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SendNotifyMessageW,
    SystemParametersInfoW, WM_SETTINGCHANGE,
};
use windows::core::PCWSTR;

/// Tells every window that system parameter `action` changed; returns at once.
pub(crate) fn announce(action: SYSTEM_PARAMETERS_INFO_ACTION) {
    // SAFETY: no pointers are passed.
    let _ = unsafe {
        SendNotifyMessageW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(action.0 as usize),
            LPARAM(0),
        )
    };
}

/// Tells every window that the settings of `section` ("intl", "ImmersiveColorSet") changed.
/// They have to be waited for, one after the other: on a thread of its own.
pub(crate) fn broadcast(section: PCWSTR) {
    let section = section.0 as usize; // a string of the program's own, which never goes
    let _ = std::thread::Builder::new()
        .name("settings-broadcast".into())
        .spawn(move || {
            let mut result = 0usize;
            // SAFETY: a static string; windows that hang are skipped, the wait for each is
            // bounded.
            unsafe {
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(section as isize),
                    SMTO_ABORTIFHUNG,
                    500,
                    Some(&mut result),
                );
            }
        });
}

/// Sets a parameter for this session and tells windows.
///
/// # Safety
/// `value` must be what `action` documents for `pvParam`, valid for the call.
pub(crate) unsafe fn set(
    action: SYSTEM_PARAMETERS_INFO_ACTION,
    param: u32,
    value: Option<*mut core::ffi::c_void>,
) -> crate::Result<()> {
    // SAFETY: per the contract.
    unsafe { SystemParametersInfoW(action, param, value, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))? };
    announce(action);
    Ok(())
}

/// Sets a parameter, keeps it in the user's profile, and tells windows.
///
/// # Safety
/// As for [`set`].
pub(crate) unsafe fn save(
    action: SYSTEM_PARAMETERS_INFO_ACTION,
    param: u32,
    value: Option<*mut core::ffi::c_void>,
) -> crate::Result<()> {
    // SAFETY: per the contract.
    unsafe { SystemParametersInfoW(action, param, value, SPIF_UPDATEINIFILE)? };
    announce(action);
    Ok(())
}
