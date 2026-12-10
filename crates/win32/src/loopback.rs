//! Hearing what this PC plays (the default device's mix, not a microphone), for pictures of
//! the music. An [`Ear`] listens for one thread, which it wakes (`unpark`) when an app
//! begins or stops playing, or another device becomes the default one: between that nothing
//! has to be asked.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/audiopolicy/nf-audiopolicy-iaudiosessionmanager2-registersessionnotification>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/audiopolicy/nn-audiopolicy-iaudiosessionevents>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/endpointvolume/nn-endpointvolume-iaudiometerinformation>

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::thread::Thread;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive, DEVICE_STATE,
    EDataFlow, ERole, IAudioCaptureClient, IAudioClient, IAudioSessionControl, IAudioSessionEvents,
    IAudioSessionEvents_Impl, IAudioSessionManager2, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{BOOL, GUID, PCWSTR};
use windows_core::{Ref, implement};

/// Samples a second, whatever the device's.
pub const RATE: u32 = 48_000;
/// `WAVE_FORMAT_IEEE_FLOAT` (mmreg.h).
const FLOAT: u16 = 3;
/// How much the device keeps for us, in tenths of microseconds: a fifth of a second.
const KEPT: i64 = 2_000_000;

/// What the callbacks, which come on threads of Windows', tell the listening one.
struct Told {
    thread: Thread,
    /// Another device is the default one, or the sessions are others.
    device: AtomicBool,
    sessions: AtomicBool,
}

impl Told {
    fn wake(&self) {
        self.thread.unpark();
    }
}

#[implement(IAudioSessionEvents)]
struct SessionEvents(Arc<Told>);

impl IAudioSessionEvents_Impl for SessionEvents_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnChannelVolumeChanged(
        &self,
        _: u32,
        _: *const f32,
        _: u32,
        _: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> windows::core::Result<()> {
        self.0.wake();
        Ok(())
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows::core::Result<()> {
        self.0.sessions.store(true, SeqCst);
        self.0.wake();
        Ok(())
    }
}

#[implement(IAudioSessionNotification)]
struct NewSessions(Arc<Told>);

impl IAudioSessionNotification_Impl for NewSessions_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        self.0.sessions.store(true, SeqCst);
        self.0.wake();
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct Devices(Arc<Told>);

impl IMMNotificationClient_Impl for Devices_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            self.0.device.store(true, SeqCst);
            self.0.wake();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The default device, and who plays on it.
struct Output {
    device: IMMDevice,
    manager: IAudioSessionManager2,
    news: IAudioSessionNotification,
    sessions: Vec<(IAudioSessionControl, IAudioSessionEvents)>,
    meter: IAudioMeterInformation,
}

impl Output {
    fn open(all: &IMMDeviceEnumerator, told: &Arc<Told>) -> crate::Result<Self> {
        // SAFETY: COM is initialized on this thread ([`Ear::new`]); interfaces are released
        // on drop; the callbacks are only told apart by their counted references.
        unsafe {
            let device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let meter = device.Activate(CLSCTX_ALL, None)?;
            let news: IAudioSessionNotification = NewSessions(told.clone()).into();
            manager.RegisterSessionNotification(&news)?;
            let mut o = Self {
                device,
                manager,
                news,
                sessions: Vec::new(),
                meter,
            };
            o.look(told)?;
            Ok(o)
        }
    }

    /// Finds the sessions there are. (Windows tells of new ones only after this was done.)
    fn look(&mut self, told: &Arc<Told>) -> crate::Result<()> {
        self.leave();
        // SAFETY: live interfaces.
        unsafe {
            let list = self.manager.GetSessionEnumerator()?;
            for i in 0..list.GetCount()? {
                let Ok(s) = list.GetSession(i) else { continue };
                let events: IAudioSessionEvents = SessionEvents(told.clone()).into();
                if s.RegisterAudioSessionNotification(&events).is_ok() {
                    self.sessions.push((s, events));
                }
            }
        }
        Ok(())
    }

    fn leave(&mut self) {
        for (s, e) in self.sessions.drain(..) {
            // SAFETY: what `look` registered.
            let _ = unsafe { s.UnregisterAudioSessionNotification(&e) };
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.leave();
        // SAFETY: what `open` registered.
        let _ = unsafe { self.manager.UnregisterSessionNotification(&self.news) };
    }
}

/// The device's mix while it is recorded.
struct Tap {
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: a live client.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Listens for the thread that made it, and stays on it.
pub struct Ear {
    all: IMMDeviceEnumerator,
    devices: IMMNotificationClient,
    told: Arc<Told>,
    output: Option<Output>,
    tap: Option<Tap>,
}

impl Ear {
    /// The thread needs a multithreaded COM apartment ([`crate::com::init_mta`]).
    pub fn new() -> crate::Result<Self> {
        let told = Arc::new(Told {
            thread: std::thread::current(),
            device: AtomicBool::new(true),
            sessions: AtomicBool::new(false),
        });
        // SAFETY: COM is initialized on this thread; the registration is undone on drop.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let devices: IMMNotificationClient = Devices(told.clone()).into();
            all.RegisterEndpointNotificationCallback(&devices)?;
            let mut e = Self {
                all,
                devices,
                told,
                output: None,
                tap: None,
            };
            e.refresh();
            Ok(e)
        }
    }

    /// Follows what changed since the last time: do it after every wake-up.
    pub fn refresh(&mut self) {
        if self.told.device.swap(false, SeqCst) {
            self.tap = None;
            self.output = Output::open(&self.all, &self.told).ok(); // none: no device
        } else if self.told.sessions.swap(false, SeqCst)
            && let Some(o) = &mut self.output
            && o.look(&self.told).is_err()
        {
            self.output = None;
        }
    }

    /// Whether some app has a sound stream running (which may be silent).
    pub fn anyone(&self) -> bool {
        let Some(o) = &self.output else { return false };
        o.sessions.iter().any(|(s, _)| {
            // SAFETY: a live session.
            unsafe { s.GetState() }.is_ok_and(|s| s == AudioSessionStateActive)
        })
    }

    /// How loud it is now, 0 to 1.
    pub fn peak(&self) -> f32 {
        let Some(o) = &self.output else { return 0.0 };
        // SAFETY: a live meter.
        unsafe { o.meter.GetPeakValue() }.unwrap_or(0.0)
    }

    /// Begins to hear, if it does not yet.
    pub fn open(&mut self) -> crate::Result<()> {
        if self.tap.is_some() {
            return Ok(());
        }
        let Some(o) = &self.output else {
            return Err(crate::Error::empty());
        };
        let format = WAVEFORMATEX {
            wFormatTag: FLOAT,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: live device; `format` outlives Initialize, which copies it; interfaces are
        // released on drop.
        unsafe {
            let client: IAudioClient = o.device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                KEPT,
                0,
                &format,
                None,
            )?;
            let capture = client.GetService()?;
            client.Start()?;
            self.tap = Some(Tap { client, capture });
        }
        Ok(())
    }

    /// Stops hearing.
    pub fn close(&mut self) {
        self.tap = None;
    }

    /// Adds what was heard since the last time (one channel) to `out`. Whether any of it
    /// was not silence.
    pub fn read(&mut self, out: &mut Vec<f32>) -> crate::Result<bool> {
        let Some(t) = &self.tap else {
            return Ok(false);
        };
        let mut any = false;
        // SAFETY: GetBuffer gives `frames` frames of two floats each, as asked for, which
        // are read before ReleaseBuffer.
        let r = unsafe {
            (|| {
                while t.capture.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (core::ptr::null_mut(), 0, 0);
                    t.capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                    if silent || data.is_null() {
                        out.resize(out.len() + frames as usize, 0.0);
                    } else {
                        let both =
                            core::slice::from_raw_parts(data.cast::<f32>(), frames as usize * 2);
                        out.extend(both.as_chunks::<2>().0.iter().map(|[l, r]| {
                            let v = (l + r) / 2.0;
                            any |= v.abs() > 1e-4;
                            v
                        }));
                    }
                    t.capture.ReleaseBuffer(frames)?;
                }
                Ok(any)
            })()
        };
        if r.is_err() {
            // The device is gone, or has another format now.
            self.tap = None;
        }
        r
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: what `new` registered.
        let _ = unsafe {
            self.all
                .UnregisterEndpointNotificationCallback(&self.devices)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads what this PC plays for a moment; nothing is changed or heard.
    #[test]
    #[ignore = "needs a sound device"]
    fn hears() {
        let _com = crate::com::init_mta().unwrap();
        let mut e = Ear::new().unwrap();
        println!("sessions running: {}, peak {}", e.anyone(), e.peak());
        e.open().unwrap();
        let mut v = Vec::new();
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            e.read(&mut v).unwrap();
        }
        let top = v.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        println!("{} samples, loudest {top}", v.len());
    }
}
