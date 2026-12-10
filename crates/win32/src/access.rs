//! Accessibility preferences of the current user: Sticky Keys, Filter Keys and Toggle Keys
//! (each the feature and its keyboard shortcut, such as "press Shift five times"), animation
//! effects, always-underlined access keys, and how long notifications stay. Read and written
//! with `SystemParametersInfoW`, saved to the profile and broadcast as Windows Settings does.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-stickykeys>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-filterkeys>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-togglekeys>

use windows::Win32::UI::Accessibility::{FILTERKEYS, STICKYKEYS, STICKYKEYS_FLAGS, TOGGLEKEYS};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SPI_GETFILTERKEYS, SPI_GETKEYBOARDCUES, SPI_GETMESSAGEDURATION,
    SPI_GETSTICKYKEYS, SPI_GETTOGGLEKEYS, SPI_SETCLIENTAREAANIMATION, SPI_SETFILTERKEYS,
    SPI_SETKEYBOARDCUES, SPI_SETMESSAGEDURATION, SPI_SETSTICKYKEYS, SPI_SETTOGGLEKEYS,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// The feature is on (`SKF_STICKYKEYSON`, `FKF_FILTERKEYSON`, `TKF_TOGGLEKEYSON`; WinUser.h).
const ON: u32 = 0x1;
/// Its keyboard shortcut is active (`*_HOTKEYACTIVE`, WinUser.h).
const HOTKEY: u32 = 0x4;

const NONE: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);

/// One of the three keyboard helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keys {
    Sticky,
    Filter,
    Toggle,
}

/// A keyboard helper's state: on, and its shortcut active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Helper {
    pub on: bool,
    pub shortcut: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub sticky: Option<Helper>,
    pub filter: Option<Helper>,
    pub toggle: Option<Helper>,
    pub animations: Option<bool>,
    pub underline_keys: Option<bool>,
    /// Seconds notifications stay on screen.
    pub message_seconds: Option<u32>,
}

/// Reads a helper's flags, or `None` when Windows did not answer.
fn helper_flags(k: Keys) -> Option<u32> {
    // SAFETY: each structure has its size set and `uiParam` is that size, as documented; the
    // pointer is to a local of the right type.
    unsafe {
        match k {
            Keys::Sticky => {
                let mut s = STICKYKEYS {
                    cbSize: size_of::<STICKYKEYS>() as u32,
                    ..Default::default()
                };
                SystemParametersInfoW(
                    SPI_GETSTICKYKEYS,
                    s.cbSize,
                    Some((&mut s as *mut STICKYKEYS).cast()),
                    NONE,
                )
                .ok()
                .map(|()| s.dwFlags.0)
            }
            Keys::Filter => {
                let mut s = FILTERKEYS {
                    cbSize: size_of::<FILTERKEYS>() as u32,
                    ..Default::default()
                };
                SystemParametersInfoW(
                    SPI_GETFILTERKEYS,
                    s.cbSize,
                    Some((&mut s as *mut FILTERKEYS).cast()),
                    NONE,
                )
                .ok()
                .map(|()| s.dwFlags)
            }
            Keys::Toggle => {
                let mut s = TOGGLEKEYS {
                    cbSize: size_of::<TOGGLEKEYS>() as u32,
                    ..Default::default()
                };
                SystemParametersInfoW(
                    SPI_GETTOGGLEKEYS,
                    s.cbSize,
                    Some((&mut s as *mut TOGGLEKEYS).cast()),
                    NONE,
                )
                .ok()
                .map(|()| s.dwFlags)
            }
        }
    }
}

fn get_u32(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut v = 0u32;
    // SAFETY: the actions passed here write one 32-bit value (BOOL or ULONG) through pvParam.
    unsafe { SystemParametersInfoW(action, 0, Some((&mut v as *mut u32).cast()), NONE) }
        .ok()
        .map(|()| v)
}

pub fn read() -> Prefs {
    let helper = |k| {
        helper_flags(k).map(|f| Helper {
            on: f & ON != 0,
            shortcut: f & HOTKEY != 0,
        })
    };
    Prefs {
        sticky: helper(Keys::Sticky),
        filter: helper(Keys::Filter),
        toggle: helper(Keys::Toggle),
        animations: get_u32(SPI_GETCLIENTAREAANIMATION).map(|v| v != 0),
        underline_keys: get_u32(SPI_GETKEYBOARDCUES).map(|v| v != 0),
        message_seconds: get_u32(SPI_GETMESSAGEDURATION),
    }
}

/// Sets a helper on or off and its shortcut active or not; other flags are kept.
pub fn set_helper(k: Keys, h: Helper) -> crate::Result<()> {
    let set = |flags: u32| {
        let mut f = flags & !(ON | HOTKEY);
        if h.on {
            f |= ON;
        }
        if h.shortcut {
            f |= HOTKEY;
        }
        f
    };
    // SAFETY: as in `helper_flags`: each structure is read whole, changed and written back
    // with its size in cbSize and uiParam.
    unsafe {
        match k {
            Keys::Sticky => {
                let mut s = STICKYKEYS {
                    cbSize: size_of::<STICKYKEYS>() as u32,
                    ..Default::default()
                };
                SystemParametersInfoW(
                    SPI_GETSTICKYKEYS,
                    s.cbSize,
                    Some((&mut s as *mut STICKYKEYS).cast()),
                    NONE,
                )?;
                s.dwFlags = STICKYKEYS_FLAGS(set(s.dwFlags.0));
                crate::sysparam::save(
                    SPI_SETSTICKYKEYS,
                    s.cbSize,
                    Some((&mut s as *mut STICKYKEYS).cast()),
                )
            }
            Keys::Filter => {
                let mut s = FILTERKEYS {
                    cbSize: size_of::<FILTERKEYS>() as u32,
                    ..Default::default()
                };
                SystemParametersInfoW(
                    SPI_GETFILTERKEYS,
                    s.cbSize,
                    Some((&mut s as *mut FILTERKEYS).cast()),
                    NONE,
                )?;
                s.dwFlags = set(s.dwFlags);
                crate::sysparam::save(
                    SPI_SETFILTERKEYS,
                    s.cbSize,
                    Some((&mut s as *mut FILTERKEYS).cast()),
                )
            }
            Keys::Toggle => {
                let mut s = TOGGLEKEYS {
                    cbSize: size_of::<TOGGLEKEYS>() as u32,
                    ..Default::default()
                };
                SystemParametersInfoW(
                    SPI_GETTOGGLEKEYS,
                    s.cbSize,
                    Some((&mut s as *mut TOGGLEKEYS).cast()),
                    NONE,
                )?;
                s.dwFlags = set(s.dwFlags);
                crate::sysparam::save(
                    SPI_SETTOGGLEKEYS,
                    s.cbSize,
                    Some((&mut s as *mut TOGGLEKEYS).cast()),
                )
            }
        }
    }
}

/// A "set" action whose new value goes in pvParam itself (the documentation: "The pvParam
/// parameter is a BOOL variable" / "specifies the message duration").
fn set_value(action: SYSTEM_PARAMETERS_INFO_ACTION, v: u32) -> crate::Result<()> {
    // SAFETY: the value travels in the pointer; nothing is dereferenced.
    unsafe { crate::sysparam::save(action, 0, Some(v as usize as *mut core::ffi::c_void)) }
}

/// Whether the user wants animation effects (Settings > Accessibility > Visual effects);
/// true when it cannot be read, as Windows' default.
pub fn animations() -> bool {
    get_u32(SPI_GETCLIENTAREAANIMATION).is_none_or(|v| v != 0)
}

/// Animation effects in Windows (windows opening and closing, controls fading).
pub fn set_animations(on: bool) -> crate::Result<()> {
    set_value(SPI_SETCLIENTAREAANIMATION, on as u32)
}

/// Always underline menu access keys.
pub fn set_underline_keys(on: bool) -> crate::Result<()> {
    set_value(SPI_SETKEYBOARDCUES, on as u32)
}

/// Seconds notifications stay on screen (5 to 300, as Windows Settings offers).
pub fn set_message_seconds(s: u32) -> crate::Result<()> {
    set_value(SPI_SETMESSAGEDURATION, s.clamp(5, 300))
}

const ACCESSIBILITY: &str = r"Software\Microsoft\Accessibility";

/// How large text is, in percent: 100 to 225. Windows' Settings keep it in this value, and
/// apps read it as `UISettings.TextScaleFactor`.
/// <https://learn.microsoft.com/en-us/uwp/api/windows.ui.viewmanagement.uisettings.textscalefactor>
pub fn text_scale() -> u32 {
    crate::sysinfo::reg_dword(
        windows::Win32::System::Registry::HKEY_CURRENT_USER,
        ACCESSIBILITY,
        "TextScaleFactor",
    )
    .unwrap_or(100)
}

/// Apps follow it when they start.
pub fn set_text_scale(percent: u32) -> crate::Result<()> {
    crate::userreg::set_dword(ACCESSIBILITY, "TextScaleFactor", percent.clamp(100, 225))
}

#[cfg(test)]
mod tests {
    /// Reads this user's accessibility preferences (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn reads_preferences() {
        println!("{:?}", super::read());
    }
}
