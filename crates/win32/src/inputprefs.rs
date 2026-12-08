//! Mouse and keyboard preferences of the current user: pointer speed, "Enhance pointer
//! precision" (mouse acceleration), primary button, wheel scrolling, double-click time and key
//! repeat. Read and written with `SystemParametersInfoW`; every change is saved to the user's
//! profile and broadcast (`SPIF_UPDATEINIFILE | SPIF_SENDCHANGE`), as Windows Settings does.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdoubleclicktime>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetrics>
//!   (`SM_SWAPBUTTON`)

use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MOUSEWHEEL_ROUTING_FOCUS, MOUSEWHEEL_ROUTING_MOUSE_POS, SM_SWAPBUTTON,
    SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED, SPI_GETMOUSE, SPI_GETMOUSESPEED,
    SPI_GETMOUSEWHEELROUTING, SPI_GETWHEELSCROLLLINES, SPI_SETDOUBLECLICKTIME,
    SPI_SETKEYBOARDDELAY, SPI_SETKEYBOARDSPEED, SPI_SETMOUSE, SPI_SETMOUSEBUTTONSWAP,
    SPI_SETMOUSESPEED, SPI_SETMOUSEWHEELROUTING, SPI_SETWHEELSCROLLLINES, SPIF_SENDCHANGE,
    SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};

/// `WHEEL_PAGESCROLL`: the wheel scrolls a screen at a time.
pub const PAGE_SCROLL: u32 = u32::MAX;

/// Current values; `None` where Windows did not answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    /// 1 (slowest) to 20 (fastest); Windows' default is 10.
    pub pointer_speed: Option<u32>,
    /// "Enhance pointer precision" (acceleration on).
    pub precision: Option<bool>,
    /// The right button is the primary one.
    pub swap_buttons: bool,
    /// Lines per wheel notch, or [`PAGE_SCROLL`].
    pub scroll_lines: Option<u32>,
    /// The wheel scrolls the window under the cursor, even when it is not active.
    pub scroll_inactive: Option<bool>,
    /// Milliseconds.
    pub double_click_ms: u32,
    /// 0 (about 250 ms) to 3 (about 1 s) before a held key repeats.
    pub repeat_delay: Option<u32>,
    /// 0 (slowest, about 2.5 per second) to 31 (fastest, about 30 per second).
    pub repeat_rate: Option<u32>,
}

const SAVE: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS =
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(SPIF_UPDATEINIFILE.0 | SPIF_SENDCHANGE.0);
const NONE: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);

/// A "get" action whose pvParam points to one 32-bit value.
fn get_u32(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut v = 0u32;
    // SAFETY: each action passed here writes one 32-bit integer through pvParam.
    unsafe { SystemParametersInfoW(action, 0, Some((&mut v as *mut u32).cast()), NONE) }
        .ok()
        .map(|()| v)
}

/// Reads the current preferences.
pub fn read() -> Prefs {
    let mut mouse = [0i32; 3];
    // SAFETY: SPI_GETMOUSE writes three integers (two thresholds, then acceleration).
    let precision =
        unsafe { SystemParametersInfoW(SPI_GETMOUSE, 0, Some(mouse.as_mut_ptr().cast()), NONE) }
            .ok()
            .map(|()| mouse[2] != 0);
    Prefs {
        pointer_speed: get_u32(SPI_GETMOUSESPEED),
        precision,
        // SAFETY: a plain metric query.
        swap_buttons: unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0,
        scroll_lines: get_u32(SPI_GETWHEELSCROLLLINES),
        scroll_inactive: get_u32(SPI_GETMOUSEWHEELROUTING)
            .map(|v| v == MOUSEWHEEL_ROUTING_MOUSE_POS),
        // SAFETY: a plain query.
        double_click_ms: unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()
        },
        repeat_delay: get_u32(SPI_GETKEYBOARDDELAY),
        repeat_rate: get_u32(SPI_GETKEYBOARDSPEED),
    }
}

/// A "set" action that takes its value in uiParam.
fn set_ui(action: SYSTEM_PARAMETERS_INFO_ACTION, v: u32) -> crate::Result<()> {
    // SAFETY: the actions passed here read only uiParam (pvParam is NULL, as documented).
    unsafe { SystemParametersInfoW(action, v, None, SAVE) }
}

/// Pointer speed, 1 to 20.
pub fn set_pointer_speed(speed: u32) -> crate::Result<()> {
    let v = speed.clamp(1, 20) as usize;
    // SAFETY: SPI_SETMOUSESPEED takes the speed itself in pvParam (documented: "The pvParam
    // parameter is an integer between 1 (slowest) and 20 (fastest)"); nothing is dereferenced.
    unsafe {
        SystemParametersInfoW(
            SPI_SETMOUSESPEED,
            0,
            Some(v as *mut core::ffi::c_void),
            SAVE,
        )
    }
}

/// "Enhance pointer precision". The two thresholds keep their current values (Windows'
/// defaults are 6 and 10 when acceleration is on).
pub fn set_precision(on: bool) -> crate::Result<()> {
    let mut mouse = [0i32; 3];
    // SAFETY: SPI_GETMOUSE writes three integers; SPI_SETMOUSE reads three.
    unsafe {
        SystemParametersInfoW(SPI_GETMOUSE, 0, Some(mouse.as_mut_ptr().cast()), NONE)?;
        if on && mouse[0] == 0 && mouse[1] == 0 {
            mouse[0] = 6;
            mouse[1] = 10;
        }
        mouse[2] = on as i32;
        SystemParametersInfoW(SPI_SETMOUSE, 0, Some(mouse.as_mut_ptr().cast()), SAVE)
    }
}

/// Makes the right button the primary one (`true`) or the left one.
pub fn set_swap_buttons(swap: bool) -> crate::Result<()> {
    set_ui(SPI_SETMOUSEBUTTONSWAP, swap as u32)
}

/// Lines per wheel notch (1 to 100), or [`PAGE_SCROLL`].
pub fn set_scroll_lines(lines: u32) -> crate::Result<()> {
    let v = if lines == PAGE_SCROLL {
        lines
    } else {
        lines.clamp(1, 100)
    };
    set_ui(SPI_SETWHEELSCROLLLINES, v)
}

/// Scroll the window under the cursor even when it is inactive.
pub fn set_scroll_inactive(on: bool) -> crate::Result<()> {
    let mut v = if on {
        MOUSEWHEEL_ROUTING_MOUSE_POS
    } else {
        MOUSEWHEEL_ROUTING_FOCUS
    };
    // SAFETY: SPI_SETMOUSEWHEELROUTING reads a DWORD through pvParam; uiParam is zero.
    unsafe {
        SystemParametersInfoW(
            SPI_SETMOUSEWHEELROUTING,
            0,
            Some((&mut v as *mut u32).cast()),
            SAVE,
        )
    }
}

/// Double-click time in milliseconds (200 to 900, the range Windows' own slider offers).
pub fn set_double_click(ms: u32) -> crate::Result<()> {
    set_ui(SPI_SETDOUBLECLICKTIME, ms.clamp(200, 900))
}

/// Delay before a held key repeats, 0 (short) to 3 (long).
pub fn set_repeat_delay(v: u32) -> crate::Result<()> {
    set_ui(SPI_SETKEYBOARDDELAY, v.min(3))
}

/// Key repeat rate, 0 (slow) to 31 (fast).
pub fn set_repeat_rate(v: u32) -> crate::Result<()> {
    set_ui(SPI_SETKEYBOARDSPEED, v.min(31))
}

#[cfg(test)]
mod tests {
    /// Reads this user's preferences (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn reads_preferences() {
        let p = super::read();
        println!("{p:?}");
        assert!(p.pointer_speed.is_some_and(|s| (1..=20).contains(&s)));
        assert!(p.double_click_ms > 0);
    }
}
