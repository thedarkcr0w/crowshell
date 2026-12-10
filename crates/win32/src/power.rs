//! Power plans, their settings (timeouts, buttons, saving power) and power status (Settings >
//! Power).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerenumerate>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powersetting/nf-powersetting-powergetactivescheme>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powersetactivescheme>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powersetting/nf-powersetting-powerreadacvalueindex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powerwriteacvalueindex>
//! - <https://learn.microsoft.com/en-us/windows/win32/power/power-setting-guids>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getsystempowerstatus>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powerbase/nf-powerbase-getpwrcapabilities>
//!
//! Changes apply to the user's active plan, as Windows' Power settings do; nothing here
//! touches policy.

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::System::Power::{
    ACCESS_SCHEME, GetPwrCapabilities, GetSystemPowerStatus, HPOWERNOTIFY, POWERBROADCAST_SETTING,
    PowerEnumerate, PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
    PowerReadFriendlyName, PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex,
    RegisterPowerSettingNotification, SYSTEM_POWER_CAPABILITIES, SYSTEM_POWER_STATUS,
    UnregisterPowerSettingNotification,
};
use windows::core::GUID;

// Power setting GUIDs (Microsoft Learn "Power Setting GUIDs"; the same values as the windows
// crate's SystemServices module, copied to avoid that large feature).
const GUID_CONSOLE_DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
const VIDEO: u128 = 0x7516b95f_f776_4464_8c53_06167f40cc99;
const SLEEP: u128 = 0x238c9fa8_0aad_41ed_83f4_97be242c8f20;
const BUTTONS: u128 = 0x4f971e89_eebd_4455_a8de_9e59040e7347;
const DISK: u128 = 0x0012ee47_9041_4b5d_9b77_535fba8b1442;
const USB: u128 = 0x2a737441_1930_4402_8d77_b2bebba308a3;
const PCIE: u128 = 0x501a4d13_42af_4429_9fd1_a8218c268e20;
const PROCESSOR: u128 = 0x54533251_82be_4824_96c1_47b60b740d00;
const NONE: u128 = 0xfea3413e_7e05_4911_9a71_700331f1c294;

#[derive(Clone, Debug)]
pub struct Plan {
    pub guid: GUID,
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Setting {
    /// Seconds until the display turns off (0: never), as for the other times.
    Screen,
    Sleep,
    Hibernate,
    Disk,
    /// 0 nothing, 1 sleep, 2 hibernate, 3 shut down, 4 display off.
    PowerButton,
    SleepButton,
    Lid,
    /// 0 no, 1 yes, 2 only important ones.
    WakeTimers,
    /// 0 no, 1 yes.
    UsbSuspend,
    /// 0 off, 1 moderate, 2 the most.
    PcieSaving,
    /// Percent of the processor's speed.
    CpuMost,
    /// 0 the processor slows down first, 1 the fans turn faster first.
    Cooling,
    /// The password is asked for after sleep: 0 no, 1 yes.
    /// <https://learn.microsoft.com/en-us/windows-hardware/customize/power-settings/no-subgroup-settings-prompt-for-password-on-resume>
    Password,
}

impl Setting {
    /// Its group and itself.
    fn ids(self) -> (GUID, GUID) {
        let (group, id) = match self {
            Setting::Screen => (VIDEO, 0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e),
            Setting::Sleep => (SLEEP, 0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da),
            Setting::Hibernate => (SLEEP, 0x9d7815a6_7ee4_497e_8888_515a05f02364),
            Setting::WakeTimers => (SLEEP, 0xbd3b718a_0680_4d9d_8ab2_e1d2b4ac806d),
            Setting::Disk => (DISK, 0x6738e2c4_e8a5_4a42_b16a_e040e769756e),
            Setting::PowerButton => (BUTTONS, 0x7648efa3_dd9c_4e3e_b566_50f929386280),
            Setting::SleepButton => (BUTTONS, 0x96996bc0_ad50_47ec_923b_6f41874dd9eb),
            Setting::Lid => (BUTTONS, 0x5ca83367_6e45_459f_a27b_476b1d01c936),
            Setting::UsbSuspend => (USB, 0x48e6b7a6_50f5_4782_a5d4_53bb8f07e226),
            Setting::PcieSaving => (PCIE, 0xee12f906_d277_404b_b6da_e5fa1a576df5),
            Setting::CpuMost => (PROCESSOR, 0xbc5038f7_23e0_4960_96da_33abaf5935ec),
            Setting::Cooling => (PROCESSOR, 0x94d3a615_a899_4ac5_ae2b_e4d8f634367f),
            Setting::Password => (NONE, 0x0e796bdb_100d_47d6_a2d5_f7d2daa51f51),
        };
        (GUID::from_u128(group), GUID::from_u128(id))
    }
}

/// What this PC can do and has.
#[derive(Clone, Copy, Debug, Default)]
pub struct Can {
    pub hibernate: bool,
    pub lid: bool,
    pub sleep_button: bool,
    /// It can hibernate, whether that is on or not.
    pub hibernates: bool,
    /// The ways it can sleep, in words.
    pub sleeps: Sleeps,
}

/// The ways a PC can sleep.
/// <https://learn.microsoft.com/en-us/windows/win32/power/system-power-states>
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sleeps {
    /// Modern Standby (S0).
    pub modern: bool,
    /// S1 or S2: shallow.
    pub light: bool,
    /// S3.
    pub deep: bool,
}

pub fn can() -> Can {
    let mut c = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: an out-pointer to a local.
    if unsafe { GetPwrCapabilities(&mut c) } == 0 {
        return Can::default();
    }
    Can {
        hibernate: c.SystemS4 != 0 && c.HiberFilePresent != 0,
        lid: c.LidPresent != 0,
        sleep_button: c.SleepButtonPresent != 0,
        hibernates: c.SystemS4 != 0,
        sleeps: Sleeps {
            modern: c.AoAc != 0,
            light: c.SystemS1 != 0 || c.SystemS2 != 0,
            deep: c.SystemS3 != 0,
        },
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

/// The power mode: what a plan's processor is told on top, when the plan is "Balanced".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Saving,
    Balanced,
    Fast,
}

impl Mode {
    pub const ALL: [(Mode, &'static str); 3] = [
        (Mode::Saving, "Best efficiency"),
        (Mode::Balanced, "Balanced"),
        (Mode::Fast, "Best performance"),
    ];

    fn guid(self) -> GUID {
        GUID::from_u128(match self {
            Mode::Saving => 0x961cc777_2547_4f9d_8174_7d86181b8a7a,
            Mode::Balanced => 0,
            Mode::Fast => 0xded574b5_45a0_4f42_8737_46345c09c238,
        })
    }
}

/// The power mode, plugged in or on battery; `None` when Windows doesn't say.
/// <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powergetuserconfiguredacpowermode>
pub fn mode(battery: bool) -> Option<Mode> {
    windows_core::link!("powrprof.dll" "system" fn PowerGetUserConfiguredACPowerMode(mode: *mut GUID) -> u32);
    windows_core::link!("powrprof.dll" "system" fn PowerGetUserConfiguredDCPowerMode(mode: *mut GUID) -> u32);
    let mut id = GUID::zeroed();
    // SAFETY: an out-pointer to a local, as documented.
    let e = unsafe {
        match battery {
            false => PowerGetUserConfiguredACPowerMode(&mut id),
            true => PowerGetUserConfiguredDCPowerMode(&mut id),
        }
    };
    if e != 0 {
        return None;
    }
    Mode::ALL.iter().map(|m| m.0).find(|m| m.guid() == id)
}

/// <https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powersetuserconfiguredacpowermode>
pub fn set_mode(battery: bool, mode: Mode) -> crate::Result<()> {
    windows_core::link!("powrprof.dll" "system" fn PowerSetUserConfiguredACPowerMode(mode: *const GUID) -> u32);
    windows_core::link!("powrprof.dll" "system" fn PowerSetUserConfiguredDCPowerMode(mode: *const GUID) -> u32);
    let id = mode.guid();
    // SAFETY: a pointer to a local that outlives the call, as documented.
    let e = unsafe {
        match battery {
            false => PowerSetUserConfiguredACPowerMode(&id),
            true => PowerSetUserConfiguredDCPowerMode(&id),
        }
    };
    match WIN32_ERROR(e) {
        ERROR_SUCCESS => Ok(()),
        e => Err(e.to_hresult().into()),
    }
}

/// Windows' "Balanced" plan, the only one with power modes.
pub const BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);

/// Keeps the display on while this thread shows something (a film), or not any more.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate>
pub fn keep_display_on(on: bool) {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState,
    };
    let state = match on {
        true => ES_CONTINUOUS | ES_DISPLAY_REQUIRED,
        false => ES_CONTINUOUS,
    };
    // SAFETY: plain flags, for the calling thread only.
    unsafe { SetThreadExecutionState(state) };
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

/// The plan in use.
pub fn active_guid() -> Option<GUID> {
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

/// (plugged in, on battery) values of the active plan; `None` where this PC has no such thing.
pub fn read(s: Setting) -> Option<(u32, u32)> {
    let g = active_guid()?;
    let (sub, set) = s.ids();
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

/// Sets the value for when the PC is plugged in, or on battery, in the active plan, and
/// applies it.
pub fn write(s: Setting, battery: bool, value: u32) -> crate::Result<()> {
    let g = active_guid().ok_or_else(crate::Error::empty)?;
    let (sub, set) = s.ids();
    // SAFETY: GUIDs outlive the calls.
    let r = unsafe {
        if battery {
            WIN32_ERROR(PowerWriteDCValueIndex(
                None,
                &g,
                Some(&sub),
                Some(&set),
                value,
            ))
        } else {
            PowerWriteACValueIndex(None, &g, Some(&sub), Some(&set), value)
        }
    };
    if r != ERROR_SUCCESS {
        return Err(r.to_hresult().into());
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
        assert!(read(Setting::Screen).is_some());
        assert!(read(Setting::CpuMost).is_some_and(|v| (1..=100).contains(&v.0)));
        assert!(read(Setting::PowerButton).is_some_and(|v| v.0 <= 4));
        assert!(read(Setting::Password).is_none_or(|v| v.0 <= 1));
        let _ = (status(), can());
    }
}
