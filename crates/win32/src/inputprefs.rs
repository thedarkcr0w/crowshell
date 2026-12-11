//! Mouse and keyboard preferences of the current user: pointer speed, "Enhance pointer
//! precision" (mouse acceleration), primary button, wheel scrolling, double-click time and key
//! repeat. Read and written with `SystemParametersInfoW`; every change is saved to the user's
//! profile and announced to every window, as Windows Settings does.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getdoubleclicktime>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetrics>
//!   (`SM_SWAPBUTTON`)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setcaretblinktime>

use windows::Win32::UI::WindowsAndMessaging::{
    GetCaretBlinkTime, GetSystemMetrics, MOUSEWHEEL_ROUTING_FOCUS, MOUSEWHEEL_ROUTING_MOUSE_POS,
    SM_SWAPBUTTON, SPI_GETCARETWIDTH, SPI_GETKEYBOARDDELAY, SPI_GETKEYBOARDSPEED, SPI_GETMOUSE,
    SPI_GETMOUSECLICKLOCK, SPI_GETMOUSECLICKLOCKTIME, SPI_GETMOUSEHOVERTIME, SPI_GETMOUSESPEED,
    SPI_GETMOUSEWHEELROUTING, SPI_GETSNAPTODEFBUTTON, SPI_GETWHEELSCROLLCHARS,
    SPI_GETWHEELSCROLLLINES, SPI_SETCARETWIDTH, SPI_SETDOUBLECLICKTIME, SPI_SETKEYBOARDDELAY,
    SPI_SETKEYBOARDSPEED, SPI_SETMOUSE, SPI_SETMOUSEBUTTONSWAP, SPI_SETMOUSECLICKLOCK,
    SPI_SETMOUSECLICKLOCKTIME, SPI_SETMOUSEHOVERTIME, SPI_SETMOUSESPEED, SPI_SETMOUSEWHEELROUTING,
    SPI_SETSNAPTODEFBUTTON, SPI_SETWHEELSCROLLCHARS, SPI_SETWHEELSCROLLLINES,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetCaretBlinkTime,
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
    /// Characters per notch of a wheel that is tilted.
    pub scroll_chars: Option<u32>,
    /// Holding the button a moment locks it, until the next click.
    pub click_lock: Option<bool>,
    pub click_lock_ms: Option<u32>,
    /// The pointer goes to a dialog's default button.
    pub snap_to_button: Option<bool>,
    /// How long the pointer rests on something until it counts.
    pub hover_ms: Option<u32>,
    /// How long the text cursor is seen, and not; [`NO_BLINK`].
    pub blink_ms: u32,
    /// How wide the text cursor is, in pixels.
    pub caret_width: Option<u32>,
}

/// The text cursor does not blink (`INFINITE`).
pub const NO_BLINK: u32 = u32::MAX;

const NONE: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);

/// A "get" action whose pvParam points to one 32-bit value.
fn get_u32(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut v = 0u32;
    // SAFETY: each action passed here writes one 32-bit integer through pvParam.
    unsafe { SystemParametersInfoW(action, 0, Some((&mut v as *mut u32).cast()), NONE) }
        .ok()
        .map(|()| v)
}

/// Whether a click that comes now, when another one came at `before`, is only the rest of a
/// double click. A question that takes a second click doesn't take that for an answer.
pub fn rest_of_double_click(before: std::time::Instant) -> bool {
    before.elapsed().as_millis() < u128::from(double_click_ms())
}

/// How far apart the two clicks of a double click may be, in milliseconds.
pub fn double_click_ms() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() }
}

/// How many lines a notch of the wheel scrolls, or [`PAGE_SCROLL`]. Read when the wheel turns:
/// it is in memory, and so always what the user said last.
pub fn scroll_lines() -> Option<u32> {
    get_u32(SPI_GETWHEELSCROLLLINES)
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
        scroll_lines: scroll_lines(),
        scroll_inactive: get_u32(SPI_GETMOUSEWHEELROUTING)
            .map(|v| v == MOUSEWHEEL_ROUTING_MOUSE_POS),
        // SAFETY: a plain query.
        double_click_ms: unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()
        },
        repeat_delay: get_u32(SPI_GETKEYBOARDDELAY),
        repeat_rate: get_u32(SPI_GETKEYBOARDSPEED),
        scroll_chars: get_u32(SPI_GETWHEELSCROLLCHARS),
        click_lock: get_u32(SPI_GETMOUSECLICKLOCK).map(|v| v != 0),
        click_lock_ms: get_u32(SPI_GETMOUSECLICKLOCKTIME),
        snap_to_button: get_u32(SPI_GETSNAPTODEFBUTTON).map(|v| v != 0),
        hover_ms: get_u32(SPI_GETMOUSEHOVERTIME),
        // SAFETY: a plain query.
        blink_ms: unsafe { GetCaretBlinkTime() },
        caret_width: get_u32(SPI_GETCARETWIDTH),
    }
}

/// What is connected besides a mouse and a keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Others {
    pub touchpad: bool,
    pub touch: bool,
    pub pen: bool,
}

/// What the devices say they are: "Digitizers" of the HID usage tables.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getrawinputdevicelist>
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-rid_device_info_hid>
pub fn others() -> Others {
    use windows::Win32::UI::Input::{
        GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RID_DEVICE_INFO,
        RIDI_DEVICEINFO, RIM_TYPEHID,
    };
    let mut all = [RAWINPUTDEVICELIST::default(); 128];
    let mut n = all.len() as u32;
    let size = size_of::<RAWINPUTDEVICELIST>() as u32;
    // SAFETY: the array has room for as many as said.
    let got = unsafe { GetRawInputDeviceList(Some(all.as_mut_ptr()), &mut n, size) };
    let mut out = Others::default();
    for d in all
        .iter()
        .take(if got == u32::MAX { 0 } else { got as usize })
    {
        if d.dwType != RIM_TYPEHID {
            continue;
        }
        let mut info = RID_DEVICE_INFO {
            cbSize: size_of::<RID_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        let mut size = info.cbSize;
        // SAFETY: room for one of these, as said.
        let got = unsafe {
            GetRawInputDeviceInfoW(
                Some(d.hDevice),
                RIDI_DEVICEINFO,
                Some((&raw mut info).cast()),
                &mut size,
            )
        };
        if got == u32::MAX || got == 0 {
            continue;
        }
        // SAFETY: it is a HID device, for which Windows fills in this part.
        let (page, usage) = unsafe { (info.Anonymous.hid.usUsagePage, info.Anonymous.hid.usUsage) };
        match (page, usage) {
            (0x0D, 0x01 | 0x02) => out.pen = true,
            (0x0D, 0x04) => out.touch = true,
            (0x0D, 0x05) => out.touchpad = true,
            _ => {}
        }
    }
    out
}

impl Others {
    /// Which, in words. (Pure; unit tested.)
    pub fn text(self) -> String {
        let all = [
            (self.touchpad, "a touchpad"),
            (self.touch, "a touch screen"),
            (self.pen, "a pen"),
        ];
        let there: Vec<&str> = all.iter().filter(|a| a.0).map(|a| a.1).collect();
        match there.is_empty() {
            true => "None is connected".into(),
            false => format!(
                "Connected: {}. Windows sets up its gestures by itself",
                there.join(", ")
            ),
        }
    }
}

/// A "set" action that takes its value in uiParam.
fn set_ui(action: SYSTEM_PARAMETERS_INFO_ACTION, v: u32) -> crate::Result<()> {
    // SAFETY: the actions passed here read only uiParam (pvParam is NULL, as documented).
    unsafe { crate::sysparam::save(action, v, None) }
}

/// Pointer speed, 1 to 20.
pub fn set_pointer_speed(speed: u32) -> crate::Result<()> {
    let v = speed.clamp(1, 20) as usize;
    // SAFETY: SPI_SETMOUSESPEED takes the speed itself in pvParam (documented: "The pvParam
    // parameter is an integer between 1 (slowest) and 20 (fastest)"); nothing is dereferenced.
    unsafe { crate::sysparam::save(SPI_SETMOUSESPEED, 0, Some(v as *mut core::ffi::c_void)) }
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
        crate::sysparam::save(SPI_SETMOUSE, 0, Some(mouse.as_mut_ptr().cast()))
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
        crate::sysparam::save(
            SPI_SETMOUSEWHEELROUTING,
            0,
            Some((&mut v as *mut u32).cast()),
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

/// Characters per notch of a wheel that is tilted, 1 to 100.
pub fn set_scroll_chars(v: u32) -> crate::Result<()> {
    set_ui(SPI_SETWHEELSCROLLCHARS, v.clamp(1, 100))
}

/// A "set" action that takes its value itself in pvParam.
fn set_pv(action: SYSTEM_PARAMETERS_INFO_ACTION, v: u32) -> crate::Result<()> {
    // SAFETY: the actions passed here take a number in pvParam; nothing is dereferenced.
    unsafe { crate::sysparam::save(action, 0, Some(v as usize as *mut core::ffi::c_void)) }
}

/// ClickLock on or off.
pub fn set_click_lock(on: bool) -> crate::Result<()> {
    set_pv(SPI_SETMOUSECLICKLOCK, u32::from(on))
}

/// How long the button is held until ClickLock locks it, 200 to 2200 ms.
pub fn set_click_lock_ms(ms: u32) -> crate::Result<()> {
    let mut ms = ms.clamp(200, 2200);
    // Learn says that pvParam points to the time; Windows may take it as the time itself.
    // What it took is checked before it is saved.
    // SAFETY: a DWORD that outlives the call, as documented.
    let by_pointer = unsafe {
        SystemParametersInfoW(
            SPI_SETMOUSECLICKLOCKTIME,
            0,
            Some((&mut ms as *mut u32).cast()),
            NONE,
        )
    };
    if by_pointer.is_ok() && get_u32(SPI_GETMOUSECLICKLOCKTIME) == Some(ms) {
        // SAFETY: as above.
        return unsafe {
            crate::sysparam::save(
                SPI_SETMOUSECLICKLOCKTIME,
                0,
                Some((&mut ms as *mut u32).cast()),
            )
        };
    }
    set_pv(SPI_SETMOUSECLICKLOCKTIME, ms)
}

/// The pointer goes to a dialog's default button, or not.
pub fn set_snap_to_button(on: bool) -> crate::Result<()> {
    set_ui(SPI_SETSNAPTODEFBUTTON, u32::from(on))
}

/// How long the pointer rests on something until it counts, 100 to 2000 ms.
pub fn set_hover(ms: u32) -> crate::Result<()> {
    set_ui(SPI_SETMOUSEHOVERTIME, ms.clamp(100, 2000))
}

/// How wide the text cursor is, 1 to 20 pixels.
pub fn set_caret_width(px: u32) -> crate::Result<()> {
    set_pv(SPI_SETCARETWIDTH, px.clamp(1, 20))
}

/// How long the text cursor is seen, and not: 200 to 1200 ms, or [`NO_BLINK`]. Kept where
/// Windows' keyboard settings keep it.
pub fn set_blink(ms: u32) -> crate::Result<()> {
    let ms = match ms {
        NO_BLINK => NO_BLINK,
        ms => ms.clamp(200, 1200),
    };
    // SAFETY: a plain call.
    unsafe { SetCaretBlinkTime(ms)? };
    // "-1" for one that does not blink.
    let kept = (ms as i32).to_string();
    crate::userreg::set_text(r"Control Panel\Desktop", "CursorBlinkRate", &kept)
}

/// Key repeat rate, 0 (slow) to 31 (fast).
pub fn set_repeat_rate(v: u32) -> crate::Result<()> {
    set_ui(SPI_SETKEYBOARDSPEED, v.min(31))
}

#[cfg(test)]
mod tests {
    /// Reads this user's preferences (machine dependent, changes nothing).
    #[test]
    fn says_what_is_connected() {
        let none = super::Others::default();
        assert_eq!(none.text(), "None is connected");
        let some = super::Others {
            touch: true,
            pen: true,
            ..none
        };
        assert!(some.text().starts_with("Connected: a touch screen, a pen."));
    }

    #[test]
    #[ignore]
    fn reads_preferences() {
        let p = super::read();
        println!("{p:?}");
        assert!(p.pointer_speed.is_some_and(|s| (1..=20).contains(&s)));
        assert!(p.double_click_ms > 0);
    }
}
