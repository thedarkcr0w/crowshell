//! The default speakers' volume, with change notifications (Core Audio).
//!
//! `IAudioEndpointVolume` on the default render endpoint gives and sets the master level and
//! mute. Two callbacks keep a window current without polling: `IAudioEndpointVolumeCallback`
//! (level or mute changed, from any app or the keyboard) and `IMMNotificationClient` (the
//! default device changed, for example headphones plugged in). Both run on system threads and
//! only post a message; the window then reads the state on its own thread.
//!
//! Microsoft Learn: "Endpoint Volume Controls", `IMMDeviceEnumerator::GetDefaultAudioEndpoint`,
//! `IAudioEndpointVolume::RegisterControlChangeNotify`,
//! `IMMDeviceEnumerator::RegisterEndpointNotificationCallback`. Needs a COM apartment.

use windows::Win32::Foundation::{LPARAM, PROPERTYKEY, WPARAM};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::PCWSTR;
use windows_core::implement;

use crate::Win;

/// `wparam` of the notification message.
pub const CHANGED: usize = 0;
/// `wparam` when the default device changed: call [`Volume::open`] again.
pub const DEVICE_CHANGED: usize = 1;

#[implement(IAudioEndpointVolumeCallback)]
struct LevelCallback {
    hwnd: isize,
    msg: u32,
}

impl IAudioEndpointVolumeCallback_Impl for LevelCallback_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        post(self.hwnd, self.msg, CHANGED);
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DeviceCallback {
    hwnd: isize,
    msg: u32,
}

impl IMMNotificationClient_Impl for DeviceCallback_Impl {
    fn OnDeviceStateChanged(
        &self,
        _id: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _id: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eMultimedia {
            post(self.hwnd, self.msg, DEVICE_CHANGED);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(
        &self,
        _id: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

fn post(hwnd: isize, msg: u32, wparam: usize) {
    // SAFETY: called on a system thread; PostMessageW validates the handle and copies values.
    let _ = unsafe {
        PostMessageW(
            Some(windows::Win32::Foundation::HWND(
                hwnd as *mut core::ffi::c_void,
            )),
            msg,
            WPARAM(wparam),
            LPARAM(0),
        )
    };
}

/// The default speakers' volume control, with notifications posted to a window as `msg`
/// (`wparam` is [`CHANGED`] or [`DEVICE_CHANGED`]). Unregisters on drop.
pub struct Volume {
    enumerator: IMMDeviceEnumerator,
    endpoint: Option<IAudioEndpointVolume>,
    level_cb: IAudioEndpointVolumeCallback,
    device_cb: IMMNotificationClient,
}

impl Volume {
    pub fn open(win: Win, msg: u32) -> crate::Result<Self> {
        let hwnd = win.hwnd().raw().0 as isize;
        // SAFETY: COM is initialized on this thread (documented requirement); interfaces are
        // released on drop; the callbacks only post messages.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let level_cb: IAudioEndpointVolumeCallback = LevelCallback { hwnd, msg }.into();
            let device_cb: IMMNotificationClient = DeviceCallback { hwnd, msg }.into();
            enumerator.RegisterEndpointNotificationCallback(&device_cb)?;
            let mut v = Self {
                enumerator,
                endpoint: None,
                level_cb,
                device_cb,
            };
            v.rebind();
            Ok(v)
        }
    }

    /// Re-attaches to the current default device (after [`DEVICE_CHANGED`]). With no output
    /// device, the volume becomes unavailable rather than zero.
    pub fn rebind(&mut self) {
        // SAFETY: as in `open`.
        unsafe {
            if let Some(e) = self.endpoint.take() {
                let _ = e.UnregisterControlChangeNotify(&self.level_cb);
            }
            let endpoint = self
                .enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None));
            if let Ok(e) = endpoint
                && e.RegisterControlChangeNotify(&self.level_cb).is_ok()
            {
                self.endpoint = Some(e);
            }
        }
    }

    /// Master level (0..=1) and mute, or `None` when there is no output device.
    pub fn get(&self) -> Option<(f32, bool)> {
        let e = self.endpoint.as_ref()?;
        // SAFETY: live endpoint.
        unsafe {
            Some((
                e.GetMasterVolumeLevelScalar().ok()?,
                e.GetMute().ok()?.as_bool(),
            ))
        }
    }

    pub fn set_level(&self, level: f32) {
        if let Some(e) = &self.endpoint {
            // SAFETY: live endpoint; a null event context is allowed.
            let _ =
                unsafe { e.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), core::ptr::null()) };
        }
    }

    pub fn set_mute(&self, mute: bool) {
        if let Some(e) = &self.endpoint {
            // SAFETY: as above.
            let _ = unsafe { e.SetMute(mute, core::ptr::null()) };
        }
    }
}

/// Reads the default speakers' level and mute once, without notifications (for snapshots).
pub fn peek() -> Option<(f32, bool)> {
    // SAFETY: COM is initialized on this thread; interfaces are released on drop.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let e: IAudioEndpointVolume = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()?
            .Activate(CLSCTX_ALL, None)
            .ok()?;
        Some((
            e.GetMasterVolumeLevelScalar().ok()?,
            e.GetMute().ok()?.as_bool(),
        ))
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        // SAFETY: unregisters exactly what `open` and `rebind` registered.
        unsafe {
            if let Some(e) = self.endpoint.take() {
                let _ = e.UnregisterControlChangeNotify(&self.level_cb);
            }
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.device_cb);
        }
    }
}
