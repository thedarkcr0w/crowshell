//! The work area of a monitor: the part maximized windows fill. Normally Explorer's appbar
//! manager keeps it, shrinking it for the taskbar and appbars such as the dock. When nothing
//! manages appbars (no Explorer), a shell sets it itself with `SPI_SETWORKAREA`, as Microsoft
//! documents for that case, and puts it back when it exits.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//!   (`SPI_SETWORKAREA`: "pvParam ... must point to a RECT structure that contains the new work
//!   area rectangle"; the monitor is the one the rectangle is on)

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::SPI_SETWORKAREA;

use crate::PxRect;

/// Sets the work area of the monitor `work` lies on, and tells windows (`WM_SETTINGCHANGE`) so
/// maximized ones fit the new area. Never waits for them ([`crate::sysparam`]).
pub fn set(work: PxRect) -> crate::Result<()> {
    let mut r = RECT {
        left: work.left,
        top: work.top,
        right: work.right,
        bottom: work.bottom,
    };
    // SAFETY: pvParam points to a RECT that outlives the call, as documented.
    unsafe { crate::sysparam::set(SPI_SETWORKAREA, 0, Some((&mut r as *mut RECT).cast())) }
}
