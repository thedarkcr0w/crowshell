//! Sound devices in detail (Settings > Sound), what Windows' Sound window shows of them: also
//! those that are unplugged or turned off, the level in decibels and of each speaker, the
//! formats a device takes, a microphone's boost, how loud it is now, its effects, and a test
//! tone. Needs a COM apartment on the calling thread; what talks to a driver may take a moment.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/device-state-xxx-constants>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-immdevice-openpropertystore>
//!   (writing a device's properties needs an administrator)
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/pkey-device-devicedesc>
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/pkey-audioendpoint-disable-sysfx>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nn-endpointvolume-iaudioendpointvolume>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nn-endpointvolume-iaudiometerinformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient-isformatsupported>
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/devicetopology-api>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.media.audio.spatialaudiodeviceconfiguration>

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use windows::Media::Audio::{SpatialAudioDeviceConfiguration, SpatialAudioFormatSubtype};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_DeviceDesc;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AudioSessionStateActive, DEVICE_STATE,
    DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATE_UNPLUGGED, IAudioClient,
    IAudioRenderClient, IAudioVolumeLevel, IDeviceTopology, IMMDevice, IPart,
    PKEY_AudioEndpoint_Disable_SysFx, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
    eCapture, eCommunications, eMultimedia, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, KSNODETYPE_VOLUME};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToStringAlloc, PropVariantToUInt32,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree, STGM_READ, STGM_READWRITE};
use windows::core::{GUID, HSTRING, Interface, PWSTR};

use crate::sound::{default_id, device, endpoint_volume, enumerator, format, id_of, name_of};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Ready,
    /// Nothing is in its socket.
    Unplugged,
    /// Turned off, here or in Windows' Sound window.
    Off,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Endpoint {
    pub id: String,
    /// "Speakers (Realtek Audio)".
    pub name: String,
    /// The part of the name that can be changed: "Speakers".
    pub short: String,
    pub output: bool,
    pub state: State,
    pub default: bool,
    /// The one calls use.
    pub calls: bool,
    /// Samples a second, bits, channels.
    pub format: Option<(u32, u16, u16)>,
    /// Level 0 to 1, and mute.
    pub volume: Option<(f32, bool)>,
    /// Decibels: now, the least and the most.
    pub db: Option<(f32, f32, f32)>,
    /// The level of each speaker, 0 to 1.
    pub channels: Vec<f32>,
    /// The effects of its driver run; `None` when Windows doesn't say.
    pub effects: Option<bool>,
}

/// Takes the string Windows allocated.
fn taken(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string from CoTaskMemAlloc, freed once and not used after.
    unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

/// Reads one property of a device.
fn property<T>(
    d: &IMMDevice,
    key: &PROPERTYKEY,
    read: impl FnOnce(&PROPVARIANT) -> Option<T>,
) -> Option<T> {
    // SAFETY: a read-only property store; the PROPVARIANT is cleared once.
    unsafe {
        let store = d.OpenPropertyStore(STGM_READ).ok()?;
        let mut v = store.GetValue(key).ok()?;
        let out = read(&v);
        let _ = PropVariantClear(&mut v);
        out
    }
}

fn read_text(v: &PROPVARIANT) -> Option<String> {
    // SAFETY: `v` is initialized; the string is freed by `taken`.
    unsafe { PropVariantToStringAlloc(v) }.ok().and_then(taken)
}

/// Every device that is there or could be plugged in: outputs first, and of each kind those
/// that work first.
pub fn all() -> crate::Result<Vec<Endpoint>> {
    let en = enumerator()?;
    let mut out = Vec::new();
    for (flow, output) in [(eRender, true), (eCapture, false)] {
        let default = default_id(&en, flow, eMultimedia);
        let calls = default_id(&en, flow, eCommunications);
        let mask = DEVICE_STATE(
            DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_DISABLED.0 | DEVICE_STATE_UNPLUGGED.0,
        );
        // SAFETY: plain enumeration on a live enumerator.
        let (list, n) = unsafe {
            let list = en.EnumAudioEndpoints(flow, mask)?;
            let n = list.GetCount()?;
            (list, n)
        };
        let mut group = Vec::new();
        for i in 0..n {
            // SAFETY: `i` is below the count.
            let Ok(d) = (unsafe { list.Item(i) }) else {
                continue;
            };
            let Some(id) = id_of(&d) else { continue };
            // SAFETY: a live device.
            let state = match unsafe { d.GetState() } {
                Ok(DEVICE_STATE_ACTIVE) => State::Ready,
                Ok(DEVICE_STATE_UNPLUGGED) => State::Unplugged,
                _ => State::Off,
            };
            let name = name_of(&d).unwrap_or_else(|| "Audio device".into());
            let short = property(&d, &PKEY_Device_DeviceDesc, read_text);
            let mut e = Endpoint {
                default: default.as_ref() == Some(&id),
                calls: calls.as_ref() == Some(&id),
                format: format(&id),
                short: short.unwrap_or_else(|| name.clone()),
                name,
                id,
                output,
                state,
                volume: None,
                db: None,
                channels: Vec::new(),
                effects: property(&d, &PKEY_AudioEndpoint_Disable_SysFx, |v| {
                    // SAFETY: `v` is initialized.
                    let n = unsafe { PropVariantToUInt32(v) }.ok()?;
                    Some(n == 0)
                }),
            };
            if state == State::Ready
                && let Some(v) = endpoint_volume(&d)
            {
                levels(&v, &mut e);
            }
            group.push(e);
        }
        group.sort_by_key(|e| (e.state != State::Ready, !e.default, e.name.to_lowercase()));
        out.extend(group);
    }
    Ok(out)
}

fn levels(v: &IAudioEndpointVolume, e: &mut Endpoint) {
    // SAFETY: a live endpoint; out-pointers are locals.
    unsafe {
        e.volume = v
            .GetMasterVolumeLevelScalar()
            .ok()
            .zip(v.GetMute().ok().map(|m| m.as_bool()));
        let (mut least, mut most, mut step) = (0.0, 0.0, 0.0);
        if v.GetVolumeRange(&mut least, &mut most, &mut step).is_ok() {
            e.db = v.GetMasterVolumeLevel().ok().map(|now| (now, least, most));
        }
        let n = v.GetChannelCount().unwrap_or(0);
        e.channels = (0..n)
            .map_while(|i| v.GetChannelVolumeLevelScalar(i).ok())
            .collect();
    }
}

/// Sets the level of one speaker.
pub fn set_channel(id: &str, channel: u32, level: f32) -> crate::Result<()> {
    let v = endpoint_volume(&device(id)?).ok_or_else(crate::Error::empty)?;
    // SAFETY: a live endpoint; a null event context is allowed.
    unsafe { v.SetChannelVolumeLevelScalar(channel, level.clamp(0.0, 1.0), core::ptr::null()) }
}

/// -1 (only the left) to 1 (only the right) of the two speakers' levels.
pub fn balance_of(left: f32, right: f32) -> f32 {
    let most = left.max(right);
    if most <= 0.0 {
        return 0.0;
    }
    (right - left) / most
}

/// The levels that make a balance, as loud as `level` on the louder side.
pub fn balanced(level: f32, balance: f32) -> (f32, f32) {
    let b = balance.clamp(-1.0, 1.0);
    (level * (1.0 - b).min(1.0), level * (1.0 + b).min(1.0))
}

pub fn set_balance(id: &str, level: f32, balance: f32) -> crate::Result<()> {
    let (l, r) = balanced(level, balance);
    set_channel(id, 0, l)?;
    set_channel(id, 1, r)
}

/// What a speaker is called, by its place among so many.
pub fn speaker(channel: usize, of: usize) -> &'static str {
    const SEVEN: [&str; 8] = [
        "Front left",
        "Front right",
        "Center",
        "Subwoofer",
        "Back left",
        "Back right",
        "Side left",
        "Side right",
    ];
    const FOUR: [&str; 4] = ["Front left", "Front right", "Back left", "Back right"];
    let names: &[&str] = match of {
        1 => &["Speaker"],
        2 => &["Left", "Right"],
        4 => &FOUR,
        _ => &SEVEN,
    };
    names.get(channel).copied().unwrap_or("Speaker")
}

// --- Formats ----------------------------------------------------------------------------------

const EXTENSIBLE: u16 = 0xFFFE; // WAVE_FORMAT_EXTENSIBLE (mmreg.h)
const FLOAT: u16 = 3; // WAVE_FORMAT_IEEE_FLOAT

/// Where speakers are, by their number (KSAUDIO_SPEAKER_*, ksmedia.h).
fn mask(channels: u16) -> u32 {
    match channels {
        1 => 0x4,
        2 => 0x3,
        4 => 0x33,
        6 => 0x3F,
        8 => 0x63F,
        _ => 0,
    }
}

fn pcm(rate: u32, bits: u16, valid: u16, channels: u16) -> WAVEFORMATEXTENSIBLE {
    let align = channels * bits / 8;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: EXTENSIBLE,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(align),
            nBlockAlign: align,
            wBitsPerSample: bits,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: valid,
        },
        dwChannelMask: mask(channels),
        SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
    }
}

/// The formats (bits, samples a second) a device's hardware takes with its channels. Blocks.
pub fn formats(id: &str) -> crate::Result<Vec<(u16, u32)>> {
    let channels = format(id).map_or(2, |f| f.2);
    // SAFETY: a live device on this thread.
    let client: IAudioClient = unsafe { device(id)?.Activate(CLSCTX_ALL, None)? };
    let mut out = Vec::new();
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 384_000] {
        for (bits, forms) in [
            (16u16, &[(16u16, 16u16)][..]),
            (24, &[(24, 24), (32, 24)]),
            (32, &[(32, 32)]),
        ] {
            let takes = forms.iter().any(|&(size, valid)| {
                let f = pcm(rate, size, valid, channels);
                // SAFETY: a complete WAVEFORMATEXTENSIBLE; in exclusive mode there is no
                // closest match to free.
                unsafe {
                    client
                        .IsFormatSupported(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            (&f as *const WAVEFORMATEXTENSIBLE).cast(),
                            None,
                        )
                        .0
                        == 0
                }
            });
            if takes {
                out.push((bits, rate));
            }
        }
    }
    Ok(out)
}

// --- How loud it is ---------------------------------------------------------------------------

/// How loud a device is now, for as long as this lives: looked at on a thread of its own.
pub struct Ear {
    stop: Arc<AtomicBool>,
    /// The loudest since it was last asked, as the bits of an `f32`.
    peak: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
    pub listens: bool,
}

impl Ear {
    /// `listens` opens a microphone, which is silent unless some app does; Windows then shows
    /// that it is in use.
    pub fn new(id: &str, listens: bool) -> Option<Self> {
        let (stop, peak) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicU32::new(0)),
        );
        let (s, p, id) = (stop.clone(), peak.clone(), id.to_string());
        let thread = std::thread::Builder::new()
            .name("sound-level".into())
            .spawn(move || {
                let _com = crate::com::init_mta();
                if let Err(e) = hear(&id, listens, &s, &p) {
                    eprintln!("sound level: {}", e.message());
                }
            })
            .ok()?;
        Some(Self {
            stop,
            peak,
            thread: Some(thread),
            listens,
        })
    }

    /// The loudest since this was last asked, 0 to 1.
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }

    /// It doesn't work.
    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Ear {
    /// The thread goes by itself, in a moment.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn hear(id: &str, listen: bool, stop: &AtomicBool, peak: &AtomicU32) -> crate::Result<()> {
    let d = device(id)?;
    // SAFETY: a live device; the format is freed once, after Initialize has copied it; the
    // interfaces are released on drop, the stream after it was stopped.
    unsafe {
        let meter = d.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)?;
        let mut stream = None;
        if listen {
            let c: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
            let f = c.GetMixFormat()?;
            let r = c.Initialize(AUDCLNT_SHAREMODE_SHARED, Default::default(), 0, 0, f, None);
            CoTaskMemFree(Some(f as *const _));
            r?;
            c.Start()?;
            stream = Some(c);
        }
        while !stop.load(Ordering::Relaxed) {
            let now = meter.GetPeakValue()?;
            let _ = peak.try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
                (f32::from_bits(b) < now).then_some(now.to_bits())
            });
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some(c) = stream {
            let _ = c.Stop();
        }
    }
    Ok(())
}

// --- A test tone ------------------------------------------------------------------------------

/// Plays a short tone on one speaker of a device, as loud as the device is set. Blocks while
/// it plays.
pub fn tone(id: &str, channel: usize) -> crate::Result<()> {
    const SECONDS: f32 = 0.7;
    const HNS: i64 = 2_000_000; // a fifth of a second, in hundreds of nanoseconds
    // SAFETY: a live device on this thread; the format is read while it is there and freed
    // once; GetBuffer gives room for the frames asked for, all of which are written as floats
    // of the mix format (checked) before they are released.
    unsafe {
        let client: IAudioClient = device(id)?.Activate(CLSCTX_ALL, None)?;
        let f = client.GetMixFormat()?;
        let w = f.read_unaligned();
        let float = w.wFormatTag == FLOAT
            || w.wFormatTag == EXTENSIBLE && w.cbSize >= 22 && {
                f.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned().SubFormat
            } == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
        let r = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            Default::default(),
            HNS,
            0,
            f,
            None,
        );
        CoTaskMemFree(Some(f as *const _));
        r?;
        let (n, rate) = (usize::from(w.nChannels), w.nSamplesPerSec);
        if !float || w.wBitsPerSample != 32 || channel >= n {
            return Err(E_FAIL.into());
        }
        let render: IAudioRenderClient = client.GetService()?;
        let room = client.GetBufferSize()?;
        let total = (rate as f32 * SECONDS) as u32;
        let mut at = 0u32;
        let mut started = false;
        while at < total {
            let free = (room - client.GetCurrentPadding()?.min(room)).min(total - at);
            if free == 0 {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let to = render.GetBuffer(free)?.cast::<f32>();
            for i in 0..free {
                let t = (at + i) as f32 / rate as f32;
                let fade = (t / 0.03).min((SECONDS - t) / 0.2).clamp(0.0, 1.0);
                let v = (t * 660.0 * core::f32::consts::TAU).sin() * 0.25 * fade;
                for c in 0..n {
                    let v = if c == channel { v } else { 0.0 };
                    to.add(i as usize * n + c).write(v);
                }
            }
            render.ReleaseBuffer(free, 0)?;
            at += free;
            if !started {
                client.Start()?;
                started = true;
            }
        }
        while client.GetCurrentPadding()? > 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        client.Stop()
    }
}

// --- A microphone's own levels ----------------------------------------------------------------

/// A level in the sound card, such as "Microphone Boost", in decibels.
#[derive(Clone, PartialEq, Debug)]
pub struct Level {
    pub name: String,
    pub now: f32,
    pub least: f32,
    pub most: f32,
    pub step: f32,
}

/// Visits the levels on the way from a microphone's socket to the endpoint.
fn boosts(id: &str, mut f: impl FnMut(String, &IAudioVolumeLevel)) -> crate::Result<()> {
    fn walk(part: &IPart, depth: u32, f: &mut impl FnMut(String, &IAudioVolumeLevel)) {
        if depth > 16 {
            return;
        }
        // SAFETY: live interfaces of the topology on this thread; the name is freed once; an
        // interface Activate gave is owned by the value made from it.
        unsafe {
            if part.GetSubType().is_ok_and(|t| t == KSNODETYPE_VOLUME) {
                let name = part.GetName().ok().and_then(taken).unwrap_or_default();
                let mut raw = core::ptr::null_mut();
                let r = part.Activate(CLSCTX_ALL.0, &IAudioVolumeLevel::IID, Some(&mut raw));
                if r.is_ok() && !raw.is_null() {
                    f(name, &IAudioVolumeLevel::from_raw(raw));
                }
            }
            let Ok(list) = part.EnumPartsIncoming() else {
                return;
            };
            for i in 0..list.GetCount().unwrap_or(0) {
                if let Ok(p) = list.GetPart(i) {
                    walk(&p, depth + 1, f);
                }
            }
        }
    }
    // SAFETY: a live device on this thread; interfaces are released on drop.
    unsafe {
        let top: IDeviceTopology = device(id)?.Activate(CLSCTX_ALL, None)?;
        let other = top.GetConnector(0)?.GetConnectedTo()?;
        walk(&other.cast::<IPart>()?, 0, &mut f);
    }
    Ok(())
}

/// The levels of a microphone that its sound card has besides the endpoint's own.
pub fn levels_inside(id: &str) -> Vec<Level> {
    let mut out: Vec<Level> = Vec::new();
    let _ = boosts(id, |name, l| {
        let (mut least, mut most, mut step) = (0.0, 0.0, 0.0);
        // SAFETY: a live interface; out-pointers are locals.
        let now = unsafe {
            l.GetLevelRange(0, &mut least, &mut most, &mut step)
                .and_then(|()| l.GetLevel(0))
        };
        // The endpoint's level is one of them: it can be turned down, a boost only up.
        if let Ok(now) = now
            && least >= 0.0
            && most > least
        {
            out.push(Level {
                name: if name.is_empty() {
                    "Boost".into()
                } else {
                    name
                },
                now,
                least,
                most,
                step,
            });
        }
    });
    out
}

/// Sets a level of [`levels_inside`] by its name.
pub fn set_level_inside(id: &str, name: &str, db: f32) -> crate::Result<()> {
    let mut done = Err(crate::Error::empty());
    boosts(id, |n, l| {
        if n == name || n.is_empty() {
            // SAFETY: a live interface; no event context.
            done = unsafe { l.SetLevelUniform(db, None) };
        }
    })?;
    done
}

// --- Properties -------------------------------------------------------------------------------

fn write(id: &str, key: &PROPERTYKEY, v: &PROPVARIANT) -> crate::Result<()> {
    // SAFETY: a live device; the store copies the value.
    unsafe {
        let store = device(id)?.OpenPropertyStore(STGM_READWRITE)?;
        store.SetValue(key, v)?;
        store.Commit()
    }
}

/// Renames a device. Administrators only.
pub fn rename(id: &str, name: &str) -> crate::Result<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) || name.len() > 120 {
        return Err(E_INVALIDARG.into());
    }
    write(id, &PKEY_Device_DeviceDesc, &PROPVARIANT::from(name))
}

/// Turns the effects of a device's driver on or off; says so when Windows didn't take it.
/// Administrators only.
pub fn set_effects(id: &str, on: bool) -> crate::Result<()> {
    write(
        id,
        &PKEY_AudioEndpoint_Disable_SysFx,
        &PROPVARIANT::from(u32::from(!on)),
    )?;
    let now = property(&device(id)?, &PKEY_AudioEndpoint_Disable_SysFx, |v| {
        // SAFETY: `v` is initialized.
        unsafe { PropVariantToUInt32(v) }.ok()
    });
    match now {
        Some(n) if (n == 0) == on => Ok(()),
        _ => Err(E_FAIL.into()),
    }
}

/// The device an endpoint is to Device Manager.
/// <https://learn.microsoft.com/en-us/windows/win32/coreaudio/endpoint-id-strings>
pub fn device_id(id: &str) -> String {
    format!(r"SWD\MMDEVAPI\{id}")
}

/// Whether [`set_on`] can turn it on again: what Windows' own Sound window turned off is no
/// device any more.
pub fn can_turn_on(id: &str) -> bool {
    crate::devices::is_there(&device_id(id))
}

/// Turns an endpoint on or off. Administrators only.
pub fn set_on(id: &str, on: bool) -> crate::Result<()> {
    let have = device(id)?; // only a sound device's id
    crate::devices::set_enabled(&device_id(id), on)?;
    // Windows notices in its own time.
    for _ in 0..20 {
        // SAFETY: a live device.
        let off = unsafe { have.GetState() }.is_ok_and(|s| s == DEVICE_STATE_DISABLED);
        if !(on && off) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // One that Windows' own window turned off is not a device's to turn on.
    Err(E_FAIL.into())
}

// --- Spatial sound ----------------------------------------------------------------------------

/// Device interface of outputs (`DEVINTERFACE_AUDIO_RENDER`, mmdeviceapi.h).
const RENDER: GUID = GUID::from_u128(0xe6327cad_dcec_4949_ae8a_991e976a79d2);

/// The spatial sound of an output: its name, or that it is off; `None` when the device has
/// none.
pub fn spatial(id: &str) -> Option<&'static str> {
    let path = format!(r"\\?\SWD#MMDEVAPI#{id}#{{{RENDER:?}}}");
    let c = SpatialAudioDeviceConfiguration::GetForDeviceId(&HSTRING::from(path)).ok()?;
    if !c.IsSpatialAudioSupported().ok()? {
        return None;
    }
    let now = c.ActiveSpatialAudioFormat().ok()?.to_string_lossy();
    if now.chars().all(|c| !c.is_ascii_hexdigit() || c == '0') {
        return Some("Off");
    }
    let is = |of: crate::Result<HSTRING>| of.is_ok_and(|s| s == now.as_str());
    Some(match () {
        _ if is(SpatialAudioFormatSubtype::WindowsSonic()) => "Windows Sonic",
        _ if is(SpatialAudioFormatSubtype::DolbyAtmosForHeadphones())
            || is(SpatialAudioFormatSubtype::DolbyAtmosForHomeTheater())
            || is(SpatialAudioFormatSubtype::DolbyAtmosForSpeakers()) =>
        {
            "Dolby Atmos"
        }
        _ if is(SpatialAudioFormatSubtype::DTSHeadphoneX())
            || is(SpatialAudioFormatSubtype::DTSXUltra()) =>
        {
            "DTS"
        }
        _ => "On",
    })
}

// --- Apps -------------------------------------------------------------------------------------

/// The apps (names) that listen to a microphone now.
pub fn listening() -> Vec<String> {
    use windows::Win32::Media::Audio::{IAudioSessionControl2, IAudioSessionManager2};
    let mut out: Vec<String> = Vec::new();
    let Ok(en) = enumerator() else {
        return out;
    };
    let mut look = || -> crate::Result<()> {
        // SAFETY: live COM objects on this thread; each is released when dropped.
        unsafe {
            let list = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..list.GetCount()? {
                let mgr: IAudioSessionManager2 = list.Item(i)?.Activate(CLSCTX_ALL, None)?;
                let all = mgr.GetSessionEnumerator()?;
                for k in 0..all.GetCount()? {
                    let c = all.GetSession(k)?.cast::<IAudioSessionControl2>()?;
                    let pid = c.GetProcessId().unwrap_or(0);
                    let on = c.GetState().is_ok_and(|s| s == AudioSessionStateActive);
                    if on && pid != 0 && pid != std::process::id() {
                        let exe = crate::process::image_path(pid).ok();
                        let name = exe
                            .as_deref()
                            .and_then(crate::process::file_description)
                            .unwrap_or_else(|| format!("Process {pid}"));
                        if !out.contains(&name) {
                            out.push(name);
                        }
                    }
                }
            }
            Ok(())
        }
    };
    let _ = look();
    out
}

/// What other sounds do while there is a call, as Windows' Sound window has it: 0 they are
/// silent, 1 at 20 %, 2 at 50 %, 3 nothing happens. Windows keeps it in the user's registry
/// (`Software\Microsoft\Multimedia\Audio`, `UserDuckingPreference`); without one it is 1.
/// <https://learn.microsoft.com/en-us/windows/win32/coreaudio/stream-attenuation> describes the
/// choice, not the value.
pub fn ducking() -> u32 {
    let key = crate::registry::Key::new(crate::registry::Root::CurrentUser, DUCKING);
    let v = crate::registry::value(&key, DUCKING_VALUE).ok().flatten();
    let n = v.and_then(|v| v.number()).unwrap_or(1);
    (n as u32).min(3)
}

const DUCKING: &str = r"Software\Microsoft\Multimedia\Audio";
const DUCKING_VALUE: &str = "UserDuckingPreference";

pub fn set_ducking(v: u32) -> crate::Result<()> {
    crate::userreg::set_dword(DUCKING, DUCKING_VALUE, v.min(3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balances() {
        assert_eq!(balanced(0.5, 0.0), (0.5, 0.5));
        assert_eq!(balanced(0.5, -1.0), (0.5, 0.0));
        assert_eq!(balanced(1.0, 0.5), (0.5, 1.0));
        for b in [-1.0, -0.4, 0.0, 0.7, 1.0] {
            let (l, r) = balanced(0.8, b);
            assert!((balance_of(l, r) - b).abs() < 0.001);
        }
        assert_eq!(balance_of(0.0, 0.0), 0.0);
    }

    #[test]
    fn names_speakers() {
        assert_eq!(speaker(1, 2), "Right");
        assert_eq!(speaker(2, 4), "Back left");
        assert_eq!(speaker(3, 6), "Subwoofer");
        assert_eq!(speaker(9, 8), "Speaker");
    }

    /// Only reads.
    #[test]
    fn lists_devices() {
        let _com = crate::com::init_mta();
        let Ok(list) = all() else { return };
        for e in &list {
            eprintln!("{e:?} spatial {:?}", spatial(&e.id).filter(|_| e.output));
            if e.state == State::Ready {
                eprintln!("  inside {:?}", levels_inside(&e.id));
            }
        }
        eprintln!("listening {:?}, ducking {}", listening(), ducking());
    }
}
