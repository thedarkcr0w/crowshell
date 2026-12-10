//! Playing sound that is made while it plays: floats, two channels, to the default device.
//! <https://learn.microsoft.com/en-us/windows/win32/coreaudio/rendering-a-stream>

use core::time::Duration;

use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient,
    IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// `WAVE_FORMAT_IEEE_FLOAT` (mmreg.h).
const FLOAT: u16 = 3;
/// How much is kept ready, in tenths of microseconds: a fifth of a second.
const READY: i64 = 2_000_000;

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// An open sound device. Stays on its thread, which needs a COM apartment.
pub struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: Event,
    /// How many frames (a sample of each channel) it keeps.
    frames: u32,
    running: bool,
    pub rate: u32,
}

impl Output {
    /// Opens the default device for sound of `rate` samples a second; it is silent until
    /// [`Output::resume`].
    pub fn open(rate: u32) -> crate::Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: FLOAT,
            nChannels: 2,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: COM is initialized on this thread; `format` outlives Initialize, which
        // copies it; the event outlives the client (fields are dropped in order); interfaces
        // are released on drop.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                READY,
                0,
                &format,
                None,
            )?;
            let event = Event(CreateEventW(None, false, false, None)?);
            client.SetEventHandle(event.0)?;
            Ok(Self {
                running: false,
                frames: client.GetBufferSize()?,
                render: client.GetService()?,
                client,
                event,
                rate,
            })
        }
    }

    /// Frames that are ready and not heard yet.
    pub fn queued(&self) -> crate::Result<u32> {
        // SAFETY: live client.
        unsafe { self.client.GetCurrentPadding() }
    }

    /// How many frames there is room for now.
    pub fn room(&self) -> crate::Result<usize> {
        Ok((self.frames - self.queued()?.min(self.frames)) as usize)
    }

    /// Adds frames (left, right, ...), at most as many as there is [`Output::room`] for.
    pub fn write(&mut self, samples: &[f32]) -> crate::Result<()> {
        let frames = samples.len() / 2;
        if frames == 0 {
            return Ok(());
        }
        if frames > self.room()? {
            return Err(E_FAIL.into());
        }
        // SAFETY: GetBuffer gives room for `frames` frames of two floats each, which are
        // written before ReleaseBuffer.
        unsafe {
            let to = self.render.GetBuffer(frames as u32)?;
            core::ptr::copy_nonoverlapping(samples.as_ptr(), to.cast::<f32>(), frames * 2);
            self.render.ReleaseBuffer(frames as u32, 0)
        }
    }

    pub fn resume(&mut self) -> crate::Result<()> {
        if !self.running {
            // SAFETY: live client, which is stopped.
            unsafe { self.client.Start()? };
            self.running = true;
        }
        Ok(())
    }

    pub fn pause(&mut self) -> crate::Result<()> {
        self.running = false;
        // SAFETY: live client.
        unsafe { self.client.Stop() }
    }

    /// Forgets what is ready. Only while paused.
    pub fn forget(&mut self) -> crate::Result<()> {
        // SAFETY: live client.
        unsafe { self.client.Reset() }
    }

    /// Waits until there is room again; false when that takes too long.
    pub fn wait(&self, most: Duration) -> bool {
        // SAFETY: our own event.
        unsafe { WaitForSingleObject(self.event.0, most.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}
