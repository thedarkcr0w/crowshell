//! Setting system parameters without waiting for other apps. `SPIF_SENDCHANGE` sends
//! `WM_SETTINGCHANGE` to every window and waits for each of them: one app that does not answer
//! (a suspended Settings window, for one) then blocks the caller for good. Here the
//! parameter is set first and the windows are told without waiting.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendnotifymessagew>

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_ACTION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendNotifyMessageW, SystemParametersInfoW,
    WM_SETTINGCHANGE,
};

/// Tells every window that system parameter `action` changed; returns at once.
fn announce(action: SYSTEM_PARAMETERS_INFO_ACTION) {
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
