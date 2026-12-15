//! Waking a thread that waits: named events another process can raise, and events Windows
//! raises when the PC wakes up, a HID device comes or goes, or a registry key changes. The
//! waiting thread uses no processor time.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-createeventw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitformultipleobjects>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/powerbase/nf-powerbase-powerregistersuspendresumenotification>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_register_notification>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regnotifychangekeyvalue>

use core::ffi::c_void;
use std::time::Duration;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
    CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification, CM_Unregister_Notification,
    CR_SUCCESS, HCMNOTIFICATION,
};
use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetHidGuid;
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, PowerRegisterSuspendResumeNotification,
    PowerUnregisterSuspendResumeNotification,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, RegCloseKey,
    RegNotifyChangeKeyValue, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC};
use windows::core::PCWSTR;

/// An event: raised once, it lets one wait through.
pub struct Signal(HANDLE);

// SAFETY: an event handle may be used from any thread.
unsafe impl Send for Signal {}
// SAFETY: as above.
unsafe impl Sync for Signal {}

impl Signal {
    /// The event called `name` in this session (made if there is none yet).
    pub fn named(name: &str) -> crate::Result<Self> {
        let w = crate::wide(name);
        // SAFETY: NUL-terminated name; auto-reset, not raised; the handle is ours.
        unsafe { CreateEventW(None, false, false, PCWSTR(w.as_ptr())) }.map(Self)
    }

    /// The event called `name` (made if there is none yet) that every signed-in user may raise
    /// and wait for, also from another session when it is `Global\...`: what a program the
    /// system runs and a user's program agree on.
    /// <https://learn.microsoft.com/en-us/windows/win32/secauthz/security-descriptor-string-format>
    /// <https://learn.microsoft.com/en-us/windows/win32/sync/synchronization-object-security-and-access-rights>
    pub fn named_for_users(name: &str) -> crate::Result<Self> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
        // The system and administrators all; users SYNCHRONIZE and EVENT_MODIFY_STATE.
        let sddl = crate::wide("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x00100002;;;AU)");
        let w = crate::wide(name);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: NUL-terminated strings; the descriptor outlives the call that reads it and is
        // freed once; auto-reset, not raised; the handle is ours.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                ..Default::default()
            };
            let made = CreateEventW(Some(&sa), false, false, PCWSTR(w.as_ptr()));
            LocalFree(Some(HLOCAL(sd.0)));
            made.map(Self)
        }
    }

    /// An event of this process's own.
    pub fn new() -> crate::Result<Self> {
        // SAFETY: no name; auto-reset, not raised; the handle is ours.
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map(Self)
    }

    /// For waiting on it with something else of Windows'.
    pub(crate) fn handle(&self) -> HANDLE {
        self.0
    }

    /// Raises the event called `name`, if some process waits for it; whether one does.
    pub fn raise_named(name: &str) -> bool {
        let w = crate::wide(name);
        // SAFETY: NUL-terminated name; the handle is closed by drop.
        match unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(w.as_ptr())) } {
            Ok(h) => {
                Self(h).raise();
                true
            }
            Err(_) => false,
        }
    }

    pub fn raise(&self) {
        // SAFETY: a live event handle.
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: closes our handle once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Waits for one of the events, at most `limit` (`None`: for as long as it takes); which one.
pub fn wait_any(signals: &[&Signal], limit: Option<Duration>) -> Option<usize> {
    let handles: Vec<HANDLE> = signals.iter().map(|s| s.0).collect();
    let ms = limit.map_or(INFINITE, |d| {
        d.as_millis().min(u128::from(u32::MAX) - 1) as u32
    });
    // SAFETY: live handles, at most MAXIMUM_WAIT_OBJECTS of them.
    let r = unsafe { WaitForMultipleObjects(&handles, false, ms) };
    if r == WAIT_TIMEOUT {
        return None;
    }
    let i = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    (i < signals.len()).then_some(i)
}

/// Raises an event when the PC wakes from sleep or a HID device (or with [`DeviceWatch::usb`],
/// a USB device) comes or goes, until dropped.
pub struct DeviceWatch {
    power: *mut c_void,
    devices: HCMNOTIFICATION,
    /// What the callbacks get; stays in place until both are unregistered.
    _signal: Box<Signal>,
    _params: Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>,
}

unsafe extern "system" fn on_power(context: *const c_void, kind: u32, _: *const c_void) -> u32 {
    if kind == PBT_APMRESUMEAUTOMATIC {
        // SAFETY: the Signal registered in `DeviceWatch::new`, alive until it unregisters.
        unsafe { &*context.cast::<Signal>() }.raise();
    }
    0
}

unsafe extern "system" fn on_device(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL
        || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL
    {
        // SAFETY: the Signal registered in `DeviceWatch::new`, alive until it unregisters.
        unsafe { &*context.cast::<Signal>() }.raise();
    }
    ERROR_SUCCESS.0
}

/// `GUID_DEVINTERFACE_USB_DEVICE`
/// <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/guid-devinterface-usb-device>
const USB_DEVICE: windows::core::GUID =
    windows::core::GUID::from_u128(0xA5DCBF10_6530_11D2_901F_00C04FB951ED);

impl DeviceWatch {
    pub fn new(signal: Signal) -> Self {
        // SAFETY: no arguments.
        Self::of_class(signal, unsafe { HidD_GetHidGuid() })
    }

    /// As [`DeviceWatch::new`], for USB devices of any kind instead of HID devices.
    pub fn usb(signal: Signal) -> Self {
        Self::of_class(signal, USB_DEVICE)
    }

    fn of_class(signal: Signal, class: windows::core::GUID) -> Self {
        let signal = Box::new(signal);
        let context: *const Signal = &*signal;
        let params = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(on_power),
            Context: context as *mut c_void,
        });
        let mut power = core::ptr::null_mut();
        // SAFETY: with DEVICE_NOTIFY_CALLBACK the recipient is the parameter block, which
        // stays in place (boxed) until the registration ends in drop.
        let r = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                HANDLE(&raw const *params as *mut c_void),
                &mut power,
            )
        };
        if r != ERROR_SUCCESS {
            power = core::ptr::null_mut();
        }
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface.ClassGuid = class;
        let mut devices = HCMNOTIFICATION::default();
        // SAFETY: an initialized filter; the context stays in place until drop unregisters.
        let r = unsafe {
            CM_Register_Notification(&filter, Some(context.cast()), Some(on_device), &mut devices)
        };
        if r != CR_SUCCESS {
            devices = HCMNOTIFICATION::default();
        }
        Self {
            power,
            devices,
            _signal: signal,
            _params: params,
        }
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        if !self.power.is_null() {
            // SAFETY: the registration made in `new`, ended once.
            let _ = unsafe {
                PowerUnregisterSuspendResumeNotification(HPOWERNOTIFY(self.power as isize))
            };
        }
        if self.devices != HCMNOTIFICATION::default() {
            // SAFETY: as above; waits for callbacks that are running.
            unsafe { CM_Unregister_Notification(self.devices) };
        }
    }
}

/// A key under `HKEY_CURRENT_USER` whose values are watched.
pub struct KeyWatch {
    key: HKEY,
    /// With the keys below it.
    deep: bool,
    pub changed: Signal,
}

impl KeyWatch {
    pub fn new(sub: &str) -> Option<Self> {
        Self::open(sub, false)
    }

    /// [`KeyWatch::new`], and the keys below it as well.
    pub fn deep(sub: &str) -> Option<Self> {
        Self::open(sub, true)
    }

    fn open(sub: &str, deep: bool) -> Option<Self> {
        // SAFETY: no name: an event of our own, auto-reset.
        let changed = Signal(unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok()?);
        let w = crate::wide(sub);
        let mut key = HKEY::default();
        // SAFETY: NUL-terminated name and a local out-pointer; the key is closed by drop.
        let r = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(w.as_ptr()),
                None,
                KEY_NOTIFY,
                &mut key,
            )
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        let w = Self { key, deep, changed };
        w.arm();
        Some(w)
    }

    /// Asks for the next change; needed again after each one.
    pub fn arm(&self) {
        // SAFETY: a live key and event; asynchronous, so it returns at once.
        let _ = unsafe {
            RegNotifyChangeKeyValue(
                self.key,
                self.deep,
                REG_NOTIFY_CHANGE_LAST_SET,
                Some(self.changed.0),
                true,
            )
        };
    }
}

impl Drop for KeyWatch {
    fn drop(&mut self) {
        // SAFETY: closes our key once.
        let _ = unsafe { RegCloseKey(self.key) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raised_events_end_waits() {
        let name = format!("Local\\CrowShell.Test.{}", std::process::id());
        assert!(!Signal::raise_named(&name));
        let a = Signal::named(&name).unwrap();
        let b = Signal::named(&format!("{name}.2")).unwrap();
        let short = Some(Duration::from_millis(10));
        assert_eq!(wait_any(&[&a, &b], short), None);
        assert!(Signal::raise_named(&name));
        assert_eq!(wait_any(&[&a, &b], short), Some(0));
        b.raise();
        assert_eq!(wait_any(&[&a, &b], short), Some(1));
        assert_eq!(wait_any(&[&a, &b], short), None);
    }

    #[test]
    fn watches_end_cleanly() {
        let s = Signal::named(&format!("Local\\CrowShell.Test3.{}", std::process::id())).unwrap();
        drop(DeviceWatch::new(s));
        drop(KeyWatch::new(r"Software\Microsoft\Windows\DWM"));
        assert!(KeyWatch::new(r"Software\CrowShell\None\Such").is_none());
    }
}
