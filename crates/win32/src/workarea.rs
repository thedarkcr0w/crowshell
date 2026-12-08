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
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_SETWORKAREA, SPIF_SENDCHANGE, SystemParametersInfoW,
};

use crate::PxRect;

/// Sets the work area of the monitor `work` lies on, and tells windows (`WM_SETTINGCHANGE`) so
/// maximized ones fit the new area.
pub fn set(work: PxRect) -> crate::Result<()> {
    let mut r = RECT {
        left: work.left,
        top: work.top,
        right: work.right,
        bottom: work.bottom,
    };
    // SAFETY: pvParam points to a RECT that outlives the call, as documented.
    unsafe {
        SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some((&mut r as *mut RECT).cast()),
            SPIF_SENDCHANGE,
        )
    }
}

/// The work area a bottom band of `thickness` pixels leaves on `monitor` (pure).
pub fn above_bottom_band(monitor: PxRect, thickness: i32) -> PxRect {
    PxRect {
        bottom: (monitor.bottom - thickness).max(monitor.top),
        ..monitor
    }
}

#[cfg(test)]
mod tests {
    use super::above_bottom_band;
    use crate::PxRect;

    #[test]
    fn band_comes_off_the_bottom() {
        let m = PxRect {
            left: 2560,
            top: 0,
            right: 5120,
            bottom: 1440,
        };
        let w = above_bottom_band(m, 72);
        assert_eq!((w.left, w.top, w.right, w.bottom), (2560, 0, 5120, 1368));
        assert_eq!(above_bottom_band(m, 5000).bottom, 0);
    }
}
