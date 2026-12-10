//! Audio devices and per-app volume (Settings > Sound): every active output and input device
//! with its name, whether it is the default, its level and mute; and the apps playing on the
//! outputs (audio sessions) with their own level and mute.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdeviceenumerator-enumaudioendpoints>
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/pkey-device-friendlyname>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nn-endpointvolume-iaudioendpointvolume>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/audiopolicy/nn-audiopolicy-iaudiosessionmanager2>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nn-audioclient-isimpleaudiovolume>
//!
//! Changing the default device has no documented API; Windows' Sound settings do that.
//! Needs a COM apartment on the calling thread.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    PKEY_AudioEngine_DeviceFormat, WAVEFORMATEX, eCapture, eCommunications, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::Interface;

#[derive(Clone, Debug)]
pub struct Device {
    /// The endpoint id, for [`set_level`] and [`set_mute`].
    pub id: String,
    pub name: String,
    pub output: bool,
    pub default: bool,
    /// The one calls use.
    pub calls: bool,
    /// "24 bit, 48 kHz, 2 channels".
    pub format: Option<String>,
    /// Master level 0..=1 and mute; `None` when the device gives no volume control.
    pub volume: Option<(f32, bool)>,
}

#[derive(Clone, Debug)]
pub struct AppSession {
    pub pid: u32,
    /// The app's name (session display name, else the executable's description).
    pub name: String,
    /// Executable path, for the icon; `None` when not readable.
    pub exe: Option<String>,
    pub level: f32,
    pub muted: bool,
    /// Playing right now.
    pub active: bool,
    pub system_sounds: bool,
}

pub(crate) fn enumerator() -> crate::Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialized on this thread (documented requirement).
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub(crate) fn id_of(d: &IMMDevice) -> Option<String> {
    // SAFETY: the id string is CoTaskMemAlloc'd, read once and freed once.
    unsafe {
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

pub(crate) fn name_of(d: &IMMDevice) -> Option<String> {
    // SAFETY: read-only property store; the PROPVARIANT and the string are freed once.
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ).ok()?;
        let mut v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let s = PropVariantToStringAlloc(&v).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        });
        let _ = PropVariantClear(&mut v);
        s.filter(|s| !s.is_empty())
    }
}

pub(crate) fn endpoint_volume(d: &IMMDevice) -> Option<IAudioEndpointVolume> {
    // SAFETY: a live device; the interface is released on drop.
    unsafe { d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok() }
}

/// How a device is driven: (samples per second, bits per sample, channels), the format the
/// audio engine mixes to.
pub fn format(id: &str) -> Option<(u32, u16, u16)> {
    format_of(&device(id).ok()?)
}

/// <https://learn.microsoft.com/en-us/windows/win32/coreaudio/pkey-audioengine-deviceformat>
fn format_of(d: &IMMDevice) -> Option<(u32, u16, u16)> {
    // SAFETY: read-only property store; the PROPVARIANT is freed once. A blob holds its size
    // and data; a WAVEFORMATEX is read from it only when it is large enough.
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ).ok()?;
        let mut v = store.GetValue(&PKEY_AudioEngine_DeviceFormat).ok()?;
        let inner = &v.Anonymous.Anonymous;
        let mut out = None;
        if inner.vt == VT_BLOB {
            let blob = inner.Anonymous.blob;
            if blob.cbSize as usize >= size_of::<WAVEFORMATEX>() && !blob.pBlobData.is_null() {
                let f = blob.pBlobData.cast::<WAVEFORMATEX>().read_unaligned();
                out = Some((f.nSamplesPerSec, f.wBitsPerSample, f.nChannels));
            }
        }
        let _ = PropVariantClear(&mut v);
        out
    }
}

/// Active output devices, then input devices; defaults first.
pub fn devices() -> crate::Result<Vec<Device>> {
    let en = enumerator()?;
    let mut out = Vec::new();
    for (flow, output) in [(eRender, true), (eCapture, false)] {
        let default = default_id(&en, flow, eMultimedia);
        let calls = default_id(&en, flow, eCommunications);
        // SAFETY: plain enumeration on a live enumerator.
        let col = unsafe { en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)? };
        // SAFETY: as above.
        let n = unsafe { col.GetCount()? };
        let mut group = Vec::new();
        for i in 0..n {
            // SAFETY: `i` is below the count.
            let Ok(d) = (unsafe { col.Item(i) }) else {
                continue;
            };
            let Some(id) = id_of(&d) else { continue };
            let volume = endpoint_volume(&d).and_then(|e| {
                // SAFETY: a live endpoint.
                unsafe {
                    Some((
                        e.GetMasterVolumeLevelScalar().ok()?,
                        e.GetMute().ok()?.as_bool(),
                    ))
                }
            });
            group.push(Device {
                default: default.as_ref() == Some(&id),
                calls: calls.as_ref() == Some(&id),
                format: format_of(&d).map(|(rate, bits, n)| format_text(bits, rate, n)),
                name: name_of(&d).unwrap_or_else(|| "Audio device".into()),
                id,
                output,
                volume,
            });
        }
        group.sort_by_key(|d| !d.default);
        out.extend(group);
    }
    Ok(out)
}

pub(crate) fn default_id(en: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Option<String> {
    // SAFETY: a live enumerator; no default device returns an error.
    let d = unsafe { en.GetDefaultAudioEndpoint(flow, role) }.ok()?;
    id_of(&d)
}

pub fn format_text(bits: u16, rate: u32, channels: u16) -> String {
    let khz = rate as f32 / 1000.0;
    let channels = match channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        n => format!("{n} channels"),
    };
    format!("{bits} bit, {khz} kHz, {channels}")
}

pub(crate) fn device(id: &str) -> crate::Result<IMMDevice> {
    let w = crate::wide(id);
    // SAFETY: NUL-terminated endpoint id.
    unsafe { enumerator()?.GetDevice(windows::core::PCWSTR(w.as_ptr())) }
}

pub fn set_level(id: &str, level: f32) -> crate::Result<()> {
    let e = endpoint_volume(&device(id)?).ok_or_else(crate::Error::empty)?;
    // SAFETY: a live endpoint; a null event context is allowed.
    unsafe { e.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), core::ptr::null()) }
}

pub fn set_mute(id: &str, mute: bool) -> crate::Result<()> {
    let e = endpoint_volume(&device(id)?).ok_or_else(crate::Error::empty)?;
    // SAFETY: as above.
    unsafe { e.SetMute(mute, core::ptr::null()) }
}

// IPolicyConfig: undocumented, the interface Windows' own sound settings and apps such as
// EarTrumpet use to change the default device (ADR-0005). Definitions from EarTrumpet
// (MIT): EarTrumpet/Interop/MMDeviceAPI/IPolicyConfig.cs and PolicyConfigClient.cs, the
// variant for Windows 10 RS1 and later (and 7/8).
const CLSID_POLICY_CONFIG_CLIENT: windows::core::GUID =
    windows::core::GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_POLICY_CONFIG: windows::core::GUID =
    windows::core::GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
/// Vtable slot of `SetDefaultEndpoint(PCWSTR, ERole)`: IUnknown (3), eight methods,
/// GetPropertyValue, SetPropertyValue, then this one.
const SET_DEFAULT_ENDPOINT_SLOT: usize = 13;

/// Makes `id` the default device (console and multimedia roles, as Windows' Sound settings
/// does). Uses the undocumented IPolicyConfig (ADR-0005); fails cleanly if Windows no longer
/// offers it, and the caller then opens Windows' Sound settings.
pub fn set_default(id: &str) -> crate::Result<()> {
    set_roles(id, &[0, 1]) // eConsole, eMultimedia
}

/// Makes `id` the device calls use.
pub fn set_default_for_calls(id: &str) -> crate::Result<()> {
    set_roles(id, &[2]) // eCommunications
}

fn set_roles(id: &str, roles: &[i32]) -> crate::Result<()> {
    use windows::core::{HRESULT, IUnknown, PCWSTR};
    let w = crate::wide(id);
    // SAFETY: COM is initialized on this thread. The object is created and queried for the
    // IID; only if that succeeds is the vtable slot called, with the signature EarTrumpet
    // declares (this pointer, a NUL-terminated id, a role). The interface is released when
    // `policy` drops.
    unsafe {
        let unk: IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)?;
        let mut raw: *mut core::ffi::c_void = core::ptr::null_mut();
        unk.query(&IID_POLICY_CONFIG, &mut raw).ok()?;
        if raw.is_null() {
            return Err(crate::Error::empty());
        }
        let policy = IUnknown::from_raw(raw);
        let vtbl = *(raw as *const *const usize);
        type SetDefault = unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, i32) -> HRESULT;
        let f: SetDefault = core::mem::transmute(*vtbl.add(SET_DEFAULT_ENDPOINT_SLOT));
        for role in roles {
            f(policy.as_raw(), PCWSTR(w.as_ptr()), *role).ok()?;
        }
    }
    Ok(())
}

/// Visits each audio session on every output with its controls, those of the default output
/// first.
fn for_sessions(
    mut f: impl FnMut(&IAudioSessionControl2, &ISimpleAudioVolume),
) -> crate::Result<()> {
    let en = enumerator()?;
    // SAFETY: live COM objects on this thread; each is released when dropped.
    unsafe {
        let first = en.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        sessions_of(&first, &mut f)?;
        let id = id_of(&first);
        let all = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            let d = all.Item(i)?;
            if id_of(&d) != id {
                let _ = sessions_of(&d, &mut f);
            }
        }
    }
    Ok(())
}

fn sessions_of(
    dev: &IMMDevice,
    f: &mut impl FnMut(&IAudioSessionControl2, &ISimpleAudioVolume),
) -> crate::Result<()> {
    // SAFETY: as in `for_sessions`.
    unsafe {
        let mgr: IAudioSessionManager2 = dev.Activate(CLSCTX_ALL, None)?;
        let list = mgr.GetSessionEnumerator()?;
        for i in 0..list.GetCount()? {
            let Ok(s) = list.GetSession(i) else { continue };
            let (Ok(c2), Ok(vol)) = (
                s.cast::<IAudioSessionControl2>(),
                s.cast::<ISimpleAudioVolume>(),
            ) else {
                continue;
            };
            f(&c2, &vol);
        }
    }
    Ok(())
}

/// Every app at full level again, and none muted.
pub fn reset_sessions() -> crate::Result<()> {
    for_sessions(|_, vol| {
        // SAFETY: live session interfaces; a null event context is allowed.
        unsafe {
            let _ = vol.SetMasterVolume(1.0, core::ptr::null());
            let _ = vol.SetMute(false, core::ptr::null());
        }
    })
}

/// The apps with an audio session on an output, playing ones first.
pub fn sessions() -> crate::Result<Vec<AppSession>> {
    let mut out: Vec<AppSession> = Vec::new();
    for_sessions(|c2, vol| {
        // SAFETY: live session interfaces; the display name string is freed once.
        unsafe {
            let pid = c2.GetProcessId().unwrap_or(0);
            let system_sounds = c2.IsSystemSoundsSession().0 == 0; // S_OK means yes
            let display = c2.GetDisplayName().ok().and_then(|p| {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            });
            let exe = (pid != 0)
                .then(|| crate::process::image_path(pid).ok())
                .flatten();
            let name = if system_sounds {
                "System sounds".to_string()
            } else {
                display
                    .filter(|d| !d.is_empty() && !d.starts_with('@'))
                    .or_else(|| exe.as_deref().and_then(crate::process::file_description))
                    .or_else(|| {
                        exe.as_deref().and_then(|e| {
                            std::path::Path::new(e)
                                .file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                        })
                    })
                    .unwrap_or_else(|| format!("PID {pid}"))
            };
            let active = c2.GetState().is_ok_and(|s| s == AudioSessionStateActive);
            let level = vol.GetMasterVolume().unwrap_or(1.0);
            let muted = vol.GetMute().is_ok_and(|m| m.as_bool());
            // One row per process (apps may open several sessions).
            let same = |e: &&mut AppSession| e.pid == pid && e.system_sounds == system_sounds;
            if let Some(e) = out.iter_mut().find(same) {
                e.active |= active;
                return;
            }
            out.push(AppSession {
                pid,
                name,
                exe,
                level,
                muted,
                active,
                system_sounds,
            });
        }
    })?;
    out.sort_by_key(|s| (s.system_sounds, !s.active, s.name.to_lowercase()));
    Ok(out)
}

/// Sets the level of every session of `pid` (0 for system sounds).
pub fn set_session_level(pid: u32, system_sounds: bool, level: f32) -> crate::Result<()> {
    for_sessions(|c2, vol| {
        // SAFETY: live session interfaces; a null event context is allowed.
        unsafe {
            let is_sys = c2.IsSystemSoundsSession().0 == 0;
            if (system_sounds && is_sys)
                || (!system_sounds && c2.GetProcessId().unwrap_or(0) == pid)
            {
                let _ = vol.SetMasterVolume(level.clamp(0.0, 1.0), core::ptr::null());
            }
        }
    })
}

pub fn set_session_mute(pid: u32, system_sounds: bool, mute: bool) -> crate::Result<()> {
    for_sessions(|c2, vol| {
        // SAFETY: as above.
        unsafe {
            let is_sys = c2.IsSystemSoundsSession().0 == 0;
            if (system_sounds && is_sys)
                || (!system_sounds && c2.GetProcessId().unwrap_or(0) == pid)
            {
                let _ = vol.SetMute(mute, core::ptr::null());
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Re-applies the current default output (no change) through IPolicyConfig.
    #[test]
    #[ignore = "touches the audio policy (harmless: same device)"]
    fn sets_the_current_default_again() {
        let _com = crate::com::init_sta().unwrap();
        let d = devices().unwrap();
        let cur = d
            .iter()
            .find(|d| d.output && d.default)
            .expect("a default output");
        set_default(&cur.id).unwrap();
        let after = devices().unwrap();
        assert!(
            after
                .iter()
                .any(|d| d.output && d.default && d.id == cur.id)
        );
    }

    #[test]
    fn writes_formats() {
        assert_eq!(format_text(24, 48_000, 2), "24 bit, 48 kHz, stereo");
        assert_eq!(format_text(16, 44_100, 8), "16 bit, 44.1 kHz, 8 channels");
    }

    #[test]
    fn lists_devices_and_sessions() {
        let _com = crate::com::init_sta().unwrap();
        let d = devices().unwrap();
        // CI machines may have no audio device; this one has.
        assert!(d.iter().filter(|d| d.output && d.default).count() <= 1);
        let s = sessions().unwrap();
        assert!(s.iter().all(|s| (0.0..=1.0).contains(&s.level)));
        eprintln!("{d:#?}\n{s:#?}");
    }
}
