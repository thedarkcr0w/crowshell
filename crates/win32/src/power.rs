//! Power plans, screen and sleep timeouts, and power status (Settings > Power).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerenumerate>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powersetting/nf-powersetting-powergetactivescheme>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powersetactivescheme>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powersetting/nf-powersetting-powerreadacvalueindex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerwriteacvalueindex>
//! - <https://learn.microsoft.com/en-us/windows/win32/power/power-setting-guids>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getsystempowerstatus>
//!
//! Changes apply to the user's active plan, as Windows' Power settings do; nothing here
//! touches policy.

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::System::Power::{
    ACCESS_SCHEME, GetSystemPowerStatus, HPOWERNOTIFY, POWERBROADCAST_SETTING, PowerEnumerate,
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerReadFriendlyName,
    PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex,
    RegisterPowerSettingNotification, SYSTEM_POWER_STATUS, UnregisterPowerSettingNotification,
};
use windows::core::GUID;

// Power setting GUIDs (Microsoft Learn "Power Setting GUIDs"; the same values as the windows
// crate's SystemServices module, copied to avoid that large feature).
const GUID_VIDEO_SUBGROUP: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
const GUID_VIDEO_POWERDOWN_TIMEOUT: GUID = GUID::from_u128(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e);
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
const GUID_SLEEP_SUBGROUP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const GUID_STANDBY_TIMEOUT: GUID = GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);
const GUID_HIBERNATE_TIMEOUT: GUID = GUID::from_u128(0x9d7815a6_7ee4_497e_8888_515a05f02364);

#[derive(Clone, Debug)]
pub struct Plan {
    pub guid: GUID,
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Timeout {
    /// Turn off the display after.
    Screen,
    /// Sleep after.
    Sleep,
    /// Hibernate after.
    Hibernate,
}

impl Timeout {
    fn ids(self) -> (GUID, GUID) {
        match self {
            Timeout::Screen => (GUID_VIDEO_SUBGROUP, GUID_VIDEO_POWERDOWN_TIMEOUT),
            Timeout::Sleep => (GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT),
            Timeout::Hibernate => (GUID_SLEEP_SUBGROUP, GUID_HIBERNATE_TIMEOUT),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    /// Plugged in; `None` when unknown.
    pub on_ac: Option<bool>,
    pub battery: Option<u8>,
    pub charging: bool,
    pub has_battery: bool,
    /// Battery saver is on.
    pub saver: bool,
}

pub fn status() -> Status {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: `s` outlives the call.
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
        return Status::default();
    }
    let has_battery = s.BatteryFlag != 128 && s.BatteryFlag != 255;
    Status {
        on_ac: match s.ACLineStatus {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        battery: (has_battery && s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent),
        charging: s.BatteryFlag & 8 != 0,
        has_battery,
        saver: s.SystemStatusFlag == 1,
    }
}

/// Tells a window when the display turns on or off, until dropped (`WM_POWERBROADCAST`; see
/// [`display_on`]).
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerpowersettingnotification>
pub struct DisplayWatch(HPOWERNOTIFY);

impl DisplayWatch {
    pub fn start(win: crate::Win) -> crate::Result<Self> {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE;
        // SAFETY: our own window and a static GUID; unregistered once, on drop.
        unsafe {
            RegisterPowerSettingNotification(
                HANDLE(win.hwnd().raw().0),
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        }
        .map(Self)
    }
}

impl Drop for DisplayWatch {
    fn drop(&mut self) {
        // SAFETY: the registration made in `start`, ended once.
        let _ = unsafe { UnregisterPowerSettingNotification(self.0) };
    }
}

/// Whether a `WM_POWERBROADCAST` says the display is on now; `None` when it is about
/// something else.
pub fn display_on(m: &crate::Msg) -> Option<bool> {
    use windows::Win32::UI::WindowsAndMessaging::{PBT_POWERSETTINGCHANGE, WM_POWERBROADCAST};
    if m.id != WM_POWERBROADCAST || m.wparam != PBT_POWERSETTINGCHANGE as usize || m.lparam == 0 {
        return None;
    }
    // SAFETY: for this event lparam points to a POWERBROADCAST_SETTING that is valid while
    // the message is handled.
    let s = unsafe { &*(m.lparam as *const POWERBROADCAST_SETTING) };
    (s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE).then_some(s.Data[0] != 0)
}

fn active_guid() -> Option<GUID> {
    let mut p: *mut GUID = core::ptr::null_mut();
    // SAFETY: on success `p` is a LocalAlloc'd GUID, read once and freed once.
    unsafe {
        if PowerGetActiveScheme(None, &mut p) != ERROR_SUCCESS || p.is_null() {
            return None;
        }
        let g = *p;
        let _ = LocalFree(Some(HLOCAL(p.cast())));
        Some(g)
    }
}

fn friendly_name(guid: &GUID) -> Option<String> {
    let mut size = 0u32;
    // SAFETY: a size query, then a read into a buffer of that size.
    unsafe {
        let _ = PowerReadFriendlyName(None, Some(guid), None, None, None, &mut size);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        if PowerReadFriendlyName(
            None,
            Some(guid),
            None,
            None,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

/// The power plans on this PC, the active one marked.
pub fn plans() -> Vec<Plan> {
    let active = active_guid();
    let mut out = Vec::new();
    for i in 0.. {
        let mut g = GUID::zeroed();
        let mut size = std::mem::size_of::<GUID>() as u32;
        // SAFETY: the buffer is one GUID, `size` bytes.
        let r = unsafe {
            PowerEnumerate(
                None,
                None,
                None,
                ACCESS_SCHEME,
                i,
                Some((&mut g as *mut GUID).cast()),
                &mut size,
            )
        };
        if r != ERROR_SUCCESS {
            break; // ERROR_NO_MORE_ITEMS
        }
        out.push(Plan {
            name: friendly_name(&g).unwrap_or_else(|| "Power plan".into()),
            active: Some(g) == active,
            guid: g,
        });
    }
    out
}

pub fn set_plan(guid: &GUID) -> crate::Result<()> {
    // SAFETY: a plan GUID from `plans`.
    let r = unsafe { PowerSetActiveScheme(None, Some(guid)) };
    if r == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(r.to_hresult().into())
    }
}

/// (plugged in, on battery) seconds of the active plan; 0 means never.
pub fn timeout(t: Timeout) -> Option<(u32, u32)> {
    let g = active_guid()?;
    let (sub, set) = t.ids();
    let (mut ac, mut dc) = (0u32, 0u32);
    // SAFETY: GUIDs outlive the calls; out-pointers are locals.
    unsafe {
        if PowerReadACValueIndex(None, Some(&g), Some(&sub), Some(&set), &mut ac) != ERROR_SUCCESS {
            return None;
        }
        let _ = PowerReadDCValueIndex(None, Some(&g), Some(&sub), Some(&set), &mut dc);
    }
    Some((ac, dc))
}

/// Sets the plugged-in timeout (and the battery one on PCs with a battery) of the active
/// plan, in seconds (0: never), and applies it.
pub fn set_timeout(t: Timeout, seconds: u32) -> crate::Result<()> {
    let g = active_guid().ok_or_else(crate::Error::empty)?;
    let (sub, set) = t.ids();
    // SAFETY: GUIDs outlive the calls.
    unsafe {
        let r = PowerWriteACValueIndex(None, &g, Some(&sub), Some(&set), seconds);
        if r != ERROR_SUCCESS {
            return Err(r.to_hresult().into());
        }
        if status().has_battery {
            let _ = PowerWriteDCValueIndex(None, &g, Some(&sub), Some(&set), seconds);
        }
    }
    // Writing to the active plan takes effect when it is set active again.
    set_plan(&g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plans_and_timeouts() {
        let p = plans();
        assert!(!p.is_empty());
        assert_eq!(p.iter().filter(|p| p.active).count(), 1, "{p:?}");
        assert!(timeout(Timeout::Screen).is_some());
        let _ = status();
    }
}
