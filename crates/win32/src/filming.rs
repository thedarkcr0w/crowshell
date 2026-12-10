//! Filming what is on the screen: a display, a part of one or a window, into an MP4 file
//! (H.264 by the graphics card's encoder, AAC), with what the PC plays and the microphone.
//! Everything happens on threads of its own, which end with the recording.
//!
//! - <https://learn.microsoft.com/en-us/windows/uwp/audio-video-camera/screen-capture>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nn-windows-graphics-capture-interop-igraphicscaptureiteminterop>
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/tutorial--using-the-sink-writer-to-encode-video>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/mfidl/nn-mfidl-imfvideosampleallocatorex>
//! - <https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording>

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{E_FAIL, HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient,
    IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture,
    eConsole, eRender,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaType, IMFSample,
    IMFSinkWriter, IMFVideoSampleAllocatorEx, MF_E_SAMPLEALLOCATOR_EMPTY,
    MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SA_D3D11_BINDFLAGS, MF_SINK_WRITER_D3D_MANAGER,
    MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateAttributes, MFCreateDXGIDeviceManager,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL,
    MFCreateVideoSampleAllocatorEx, MFMediaType_Audio, MFMediaType_Video, MFNominalRange_16_235,
    MFVideoFormat_ARGB32, MFVideoFormat_H264, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, eAVEncH264VProfile_High,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Interface, PCWSTR, factory};

use crate::{Hwnd, PxRect};

/// What is filmed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    /// The display with this rectangle, in virtual-screen pixels.
    Display(PxRect),
    /// A part of the display it is on, in virtual-screen pixels.
    Part(PxRect),
    /// A window, also where others cover it.
    Window(Hwnd),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Options {
    /// The most pictures a second.
    pub rate: u32,
    /// With what the PC plays.
    pub sound: bool,
    pub microphone: bool,
    pub pointer: bool,
}

/// Media Foundation counts in tenths of microseconds.
const SECOND: i64 = 10_000_000;
/// Sound: samples of a channel each second, two channels of 16 bits.
const RATE: usize = 48_000;
/// H.264 goes no further.
const MAX_SIDE: u32 = 4096;
/// A film ends when the drive has less room than this: it can't be played without its end.
const ROOM: u64 = 200 << 20;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    pause: AtomicBool,
    /// How long it is so far, in tenths of microseconds.
    long: AtomicI64,
    /// What could not be had (the microphone): the film goes on without it.
    note: Mutex<Option<String>>,
}

/// A film that is being made.
pub struct Filming {
    shared: Arc<Shared>,
    path: PathBuf,
    thread: Option<JoinHandle<crate::Result<()>>>,
}

impl Filming {
    /// Starts filming into `path`, which is replaced if it is there.
    pub fn start(what: What, options: Options, path: &Path) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let (s, p) = (shared.clone(), path.to_path_buf());
        let thread = std::thread::Builder::new()
            .name("filming".into())
            .spawn(move || {
                let _com = crate::com::init_mta()?;
                film(what, options, &p, &s)
            })?;
        Ok(Self {
            shared,
            path: path.to_path_buf(),
            thread: Some(thread),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn pause(&self, on: bool) {
        self.shared.pause.store(on, Ordering::Relaxed);
    }

    pub fn paused(&self) -> bool {
        self.shared.pause.load(Ordering::Relaxed)
    }

    pub fn seconds(&self) -> f64 {
        self.shared.long.load(Ordering::Relaxed) as f64 / SECOND as f64
    }

    /// What it goes on without.
    pub fn note(&self) -> Option<String> {
        let n = self.shared.note.lock();
        n.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// It ended by itself: the window that was filmed is gone, or something went wrong.
    pub fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Ends it; the file is complete then. Waits a moment.
    pub fn stop(mut self) -> crate::Result<()> {
        self.finish()
    }

    fn finish(&mut self) -> crate::Result<()> {
        self.shared.stop.store(true, Ordering::Relaxed);
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(r)) => r,
            _ => Ok(()),
        }
    }
}

impl Drop for Filming {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// Whether this Windows can do it.
pub fn possible() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

/// Bits a second for a clear picture.
fn bitrate(w: u32, h: u32, rate: u32) -> u32 {
    let per_second = u64::from(w) * u64::from(h) * u64::from(rate);
    (per_second * 9 / 100).clamp(2_000_000, 60_000_000) as u32
}

/// The size of the film for pictures of this size: even, and not too large.
fn film_size(w: u32, h: u32) -> (u32, u32) {
    let k = (f64::from(MAX_SIDE) / f64::from(w.max(h).max(1))).min(1.0);
    let even = |v: u32| ((f64::from(v) * k) as u32 & !1).max(64);
    (even(w), even(h))
}

/// Takes `n` frames (a sample for each ear) from both, added up; silence where there are none.
fn mix(a: &mut VecDeque<i16>, b: &mut VecDeque<i16>, n: usize) -> Vec<i16> {
    (0..n * 2)
        .map(|_| {
            let a = a.pop_front().unwrap_or(0);
            a.saturating_add(b.pop_front().unwrap_or(0))
        })
        .collect()
}

// --- The graphics card ---

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    manager: IMFDXGIDeviceManager,
}

impl Gpu {
    fn new() -> crate::Result<Self> {
        let make = |kind| {
            let (mut device, mut context) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            // SAFETY: no adapter and no software module; out-pointers are locals.
            unsafe {
                D3D11CreateDevice(
                    None,
                    kind,
                    HMODULE::default(),
                    flags,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }?;
            device.zip(context).ok_or_else(crate::Error::empty)
        };
        let (device, context): (ID3D11Device, ID3D11DeviceContext) =
            make(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| make(D3D_DRIVER_TYPE_WARP))?;
        // SAFETY: live device, which several threads may use, as Media Foundation asks;
        // out-pointers are locals.
        unsafe {
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let (mut token, mut manager) = (0u32, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.ok_or_else(crate::Error::empty)?;
            manager.ResetDevice(&device, token)?;
            Ok(Self {
                device,
                context,
                manager,
            })
        }
    }

    /// A picture that can be cleared and copied, and how to clear it.
    fn picture(&self, w: u32, h: u32) -> crate::Result<(ID3D11Texture2D, ID3D11RenderTargetView)> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut t, mut v) = (None, None);
        // SAFETY: live device; the description and out-pointers outlive the calls.
        unsafe {
            self.device.CreateTexture2D(&desc, None, Some(&mut t))?;
            let t: ID3D11Texture2D = t.ok_or_else(crate::Error::empty)?;
            self.device.CreateRenderTargetView(&t, None, Some(&mut v))?;
            Ok((t, v.ok_or_else(crate::Error::empty)?))
        }
    }

    fn clear(&self, v: &ID3D11RenderTargetView) {
        // SAFETY: live context and view of the same device.
        unsafe { self.context.ClearRenderTargetView(v, &[0.0, 0.0, 0.0, 1.0]) };
    }
}

// --- The file ---

/// The film's file.
struct Film {
    writer: IMFSinkWriter,
    video: u32,
    sound: Option<u32>,
    /// Pictures on their way to the encoder, used again and again.
    pool: IMFVideoSampleAllocatorEx,
}

fn both(hi: u32, lo: u32) -> u64 {
    u64::from(hi) << 32 | u64::from(lo)
}

fn attributes(n: u32) -> crate::Result<IMFAttributes> {
    let mut a = None;
    // SAFETY: the out-pointer is a local.
    unsafe { MFCreateAttributes(&mut a, n)? };
    a.ok_or_else(crate::Error::empty)
}

impl Film {
    /// A film of pictures `w` by `h`. `hardware`: the graphics card's encoder may be used.
    fn new(
        path: &Path,
        gpu: &Gpu,
        (w, h): (u32, u32),
        rate: u32,
        sound: bool,
        hardware: bool,
    ) -> crate::Result<Self> {
        let path = crate::wide(&path.to_string_lossy());
        let (out_w, out_h) = film_size(w, h);
        // SAFETY: the path is NUL-terminated; attributes and types are live COM objects whose
        // setters copy what they are given; out-pointers are locals; `from_raw` takes over
        // the reference the call gave.
        unsafe {
            let a = attributes(2)?;
            a.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &gpu.manager)?;
            a.SetUINT32(
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                u32::from(hardware),
            )?;
            let writer = MFCreateSinkWriterFromURL(PCWSTR(path.as_ptr()), None, &a)?;
            let progressive = MFVideoInterlace_Progressive.0 as u32;
            let out: IMFMediaType = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(out_w, out_h, rate))?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, progressive)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            out.SetUINT64(&MF_MT_FRAME_SIZE, both(out_w, out_h))?;
            out.SetUINT64(&MF_MT_FRAME_RATE, both(rate, 1))?;
            out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, both(1, 1))?;
            out.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            out.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            out.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            out.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            let video = writer.AddStream(&out)?;

            let input: IMFMediaType = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_ARGB32)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, progressive)?;
            input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
            input.SetUINT64(&MF_MT_FRAME_SIZE, both(w, h))?;
            input.SetUINT64(&MF_MT_FRAME_RATE, both(rate, 1))?;
            input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, both(1, 1))?;
            writer.SetInputMediaType(video, &input, None)?;

            let sound = match sound {
                true => Some(Self::add_sound(&writer)?),
                false => None,
            };

            let mut pool = core::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut pool)?;
            let pool = IMFVideoSampleAllocatorEx::from_raw(pool);
            pool.SetDirectXManager(&gpu.manager)?;
            let a = attributes(1)?;
            let bind = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0;
            a.SetUINT32(&MF_SA_D3D11_BINDFLAGS, bind as u32)?;
            pool.InitializeSampleAllocatorEx(4, 16, &a, &input)?;

            writer.BeginWriting()?;
            Ok(Self {
                writer,
                video,
                sound,
                pool,
            })
        }
    }

    fn add_sound(writer: &IMFSinkWriter) -> crate::Result<u32> {
        // SAFETY: as in `new`.
        unsafe {
            let out: IMFMediaType = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
            let stream = writer.AddStream(&out)?;
            let input: IMFMediaType = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
            input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE as u32 * 4)?;
            writer.SetInputMediaType(stream, &input, None)?;
            Ok(stream)
        }
    }

    /// Adds a picture; false: the encoder has too much to do, it was left out.
    fn picture(&self, gpu: &Gpu, t: &ID3D11Texture2D, at: i64, lasts: i64) -> crate::Result<bool> {
        // SAFETY: the sample's texture was made for pictures of `t`'s size and format by the
        // same device; GetResource gives a reference that `from_raw` owns.
        unsafe {
            let sample: IMFSample = match self.pool.AllocateSample() {
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(false),
                s => s?,
            };
            let buffer = sample.GetBufferByIndex(0)?;
            let dxgi: IMFDXGIBuffer = buffer.cast()?;
            let mut to = core::ptr::null_mut();
            dxgi.GetResource(&ID3D11Texture2D::IID, &mut to)?;
            let to = ID3D11Texture2D::from_raw(to);
            let which = dxgi.GetSubresourceIndex()?;
            gpu.context
                .CopySubresourceRegion(&to, which, 0, 0, 0, t, 0, None);
            let length = buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?;
            buffer.SetCurrentLength(length)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(lasts)?;
            self.writer.WriteSample(self.video, &sample)?;
        }
        Ok(true)
    }

    /// Adds sound (left, right, left, right...).
    fn sound(&self, samples: &[i16], at: i64) -> crate::Result<()> {
        let Some(stream) = self.sound.filter(|_| !samples.is_empty()) else {
            return Ok(());
        };
        let bytes = samples.len() * 2;
        // SAFETY: the buffer holds `bytes` bytes, written while it is locked and unlocked
        // once; the sample keeps its own reference to it.
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut to = core::ptr::null_mut();
            buffer.Lock(&mut to, None, None)?;
            core::ptr::copy_nonoverlapping(samples.as_ptr() as *const u8, to, bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(samples.len() as i64 / 2 * SECOND / RATE as i64)?;
            self.writer.WriteSample(stream, &sample)
        }
    }

    fn finish(self) -> crate::Result<()> {
        // SAFETY: live writer; nothing is written after it.
        unsafe { self.writer.Finalize() }
    }
}

// --- Sound ---

/// Hears what the PC plays, or the microphone, on a thread of its own.
struct Ear {
    heard: Arc<Mutex<VecDeque<i16>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<crate::Result<()>>>,
}

impl Ear {
    fn new(microphone: bool) -> std::io::Result<Self> {
        let heard = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (h, s) = (heard.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("filming sound".into())
            .spawn(move || {
                let _com = crate::com::init_mta()?;
                hear(microphone, &h, &s)
            })?;
        Ok(Self {
            heard,
            stop,
            thread: Some(thread),
        })
    }

    /// Why it hears nothing more.
    fn failed(&mut self) -> Option<crate::Error> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        self.thread.take()?.join().ok()?.err()
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn hear(microphone: bool, heard: &Mutex<VecDeque<i16>>, stop: &AtomicBool) -> crate::Result<()> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if !microphone {
        flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }
    // SAFETY: COM is initialized on this thread; `format` outlives Initialize, which copies
    // it; each buffer is read within the frames GetBuffer reports (4 bytes each, by the
    // format above) and released before the next; interfaces are released on drop.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let flow = if microphone { eCapture } else { eRender };
        let device = all.GetDefaultAudioEndpoint(flow, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            SECOND / 2,
            0,
            &format,
            None,
        )?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (core::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let n = frames as usize * 4;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let mut q = heard.lock().unwrap_or_else(PoisonError::into_inner);
                if silent || data.is_null() {
                    q.extend(std::iter::repeat_n(0i16, n / 2));
                } else {
                    let sound = core::slice::from_raw_parts(data, n);
                    let pairs = sound.as_chunks::<2>().0.iter();
                    q.extend(pairs.map(|c| i16::from_le_bytes(*c)));
                }
                // A second at most: nothing takes it while the film stands still.
                let extra = q.len().saturating_sub(RATE * 2);
                q.drain(..extra);
                drop(q);
                capture.ReleaseBuffer(frames)?;
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}

/// The sound of a film, kept in step with its pictures.
struct Sound {
    plays: Option<Ear>,
    microphone: Option<Ear>,
    /// Frames in the file.
    written: i64,
}

impl Sound {
    /// How much later sound arrives than it is heard, at most.
    const LAG: i64 = RATE as i64 / 8;

    fn drop_all(&self) {
        for e in [&self.plays, &self.microphone].into_iter().flatten() {
            e.heard
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
    }

    /// Writes what is due at `at`; all of it at the end.
    fn write(&mut self, film: &Film, at: i64, end: bool) -> crate::Result<()> {
        let lag = if end { 0 } else { Self::LAG };
        let due = at * RATE as i64 / SECOND - lag - self.written;
        // In pieces of a fiftieth of a second.
        if due <= 0 || due < RATE as i64 / 50 && !end {
            return Ok(());
        }
        let n = due as usize;
        let take = |e: &Option<Ear>| match e {
            Some(e) => {
                let mut q = e.heard.lock().unwrap_or_else(PoisonError::into_inner);
                // A device whose clock runs fast: what piled up is dropped.
                let most = (n + RATE / 3) * 2;
                let extra = q.len().saturating_sub(most) & !1;
                q.drain(..extra);
                let k = (n * 2).min(q.len());
                q.drain(..k).collect::<VecDeque<i16>>()
            }
            None => VecDeque::new(),
        };
        let (mut a, mut b) = (take(&self.plays), take(&self.microphone));
        let samples = mix(&mut a, &mut b, n);
        let when = self.written * SECOND / RATE as i64;
        self.written += due;
        film.sound(&samples, when)
    }
}

// --- Pictures ---

fn item_of(what: What) -> crate::Result<GraphicsCaptureItem> {
    let make = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: plain handles; a window or display that is gone fails cleanly.
    unsafe {
        match what {
            What::Window(h) => make.CreateForWindow(h.raw()),
            What::Display(r) | What::Part(r) => {
                let middle = POINT {
                    x: (r.left + r.right) / 2,
                    y: (r.top + r.bottom) / 2,
                };
                make.CreateForMonitor(MonitorFromPoint(middle, MONITOR_DEFAULTTONEAREST))
            }
        }
    }
}

/// The part of the display's pictures that is wanted: its left, top, width and height.
fn part_of(what: What, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let What::Part(r) = what else {
        return (0, 0, w, h);
    };
    let m = crate::monitor::containing((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let (ox, oy) = m.map_or((0, 0), |m| (m.monitor.left, m.monitor.top));
    let x = (r.left - ox).clamp(0, w as i32 - 2) as u32;
    let y = (r.top - oy).clamp(0, h as i32 - 2) as u32;
    let right = (r.right - ox).clamp(x as i32 + 2, w as i32) as u32;
    let bottom = (r.bottom - oy).clamp(y as i32 + 2, h as i32) as u32;
    (x, y, right - x, bottom - y)
}

/// Pictures of what is filmed, as they come.
struct Eye {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    device: IDirect3DDevice,
    size: SizeInt32,
}

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

impl Eye {
    fn open(gpu: &Gpu, item: &GraphicsCaptureItem, pointer: bool) -> crate::Result<Self> {
        let dxgi: IDXGIDevice = gpu.device.cast()?;
        // SAFETY: a live device.
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, 3, size)?;
        let session = pool.CreateCaptureSession(item)?;
        // Without the yellow frame, if Windows lets us.
        let borderless = GraphicsCaptureAccessKind::Borderless;
        if let Ok(asked) = GraphicsCaptureAccess::RequestAccessAsync(borderless) {
            let _ = asked.join();
        }
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(pointer);
        session.StartCapture()?;
        Ok(Self {
            session,
            pool,
            device,
            size,
        })
    }

    /// The newest picture, and how much of it is one.
    fn look(&mut self, f: impl FnOnce(&ID3D11Texture2D, u32, u32)) -> crate::Result<bool> {
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = newest else {
            return Ok(false);
        };
        let size = frame.ContentSize()?;
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the frame's surface is a texture of our device, alive until it is closed.
        let t: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let w = size.Width.min(self.size.Width).max(0);
        let h = size.Height.min(self.size.Height).max(0);
        f(&t, w as u32, h as u32);
        let _ = frame.Close();
        if size != self.size && size.Width > 0 && size.Height > 0 {
            self.pool.Recreate(&self.device, FORMAT, 3, size)?;
            self.size = size;
        }
        Ok(true)
    }
}

impl Drop for Eye {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn film(what: What, o: Options, path: &Path, shared: &Shared) -> crate::Result<()> {
    crate::decode::start()?;
    let gpu = Gpu::new()?;
    let item = item_of(what)?;
    let size = item.Size()?;
    let (w, h) = (size.Width.max(0) as u32, size.Height.max(0) as u32);
    if w < 16 || h < 16 {
        return Err(crate::Error::new(E_FAIL, "there is nothing to see"));
    }
    let (x, y, pw, ph) = part_of(what, w, h);
    let rate = o.rate.clamp(5, 120);
    let with_sound = o.sound || o.microphone;
    let film = Film::new(path, &gpu, (pw, ph), rate, with_sound, true)
        .or_else(|_| Film::new(path, &gpu, (pw, ph), rate, with_sound, false))?;
    let (latest, view) = gpu.picture(pw, ph)?;
    gpu.clear(&view);
    let mut sound = Sound {
        plays: o.sound.then(|| Ear::new(false)).transpose()?,
        microphone: o.microphone.then(|| Ear::new(true)).transpose()?,
        written: 0,
    };
    let mut eye = Eye::open(&gpu, &item, o.pointer)?;
    let say = |text: String| {
        let mut note = shared.note.lock().unwrap_or_else(PoisonError::into_inner);
        *note = Some(text);
    };
    let folder = path.parent().unwrap_or(path).to_string_lossy();
    let full = || crate::files::free_space(&folder).is_some_and(|(free, _)| free < ROOM);

    let frame = Duration::from_secs(1) / rate;
    let lasts = SECOND / i64::from(rate);
    let mut began = Instant::now();
    let mut next = began;
    let mut last: Option<i64> = None;
    let mut fresh = false;
    let mut stood_since: Option<Instant> = None;
    let mut looked = began;
    // A picture more or less; what went wrong ends the film, but what there is of it is kept.
    let mut on = || -> crate::Result<bool> {
        next += frame;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
        if shared.pause.load(Ordering::Relaxed) {
            stood_since.get_or_insert_with(Instant::now);
            return Ok(true);
        }
        if let Some(t) = stood_since.take() {
            // The time it stood still is not in the film.
            began += t.elapsed();
            sound.drop_all();
        }
        let at = (began.elapsed().as_nanos() / 100) as i64;
        shared.long.store(at, Ordering::Relaxed);
        fresh |= eye.look(|t, w, h| {
            let part = D3D11_BOX {
                left: x.min(w),
                top: y.min(h),
                front: 0,
                right: (x + pw).min(w),
                bottom: (y + ph).min(h),
                back: 1,
            };
            if (part.right - part.left, part.bottom - part.top) != (pw, ph) {
                gpu.clear(&view);
            }
            // SAFETY: both textures belong to the device; the box lies within both.
            unsafe {
                gpu.context
                    .CopySubresourceRegion(&latest, 0, 0, 0, 0, t, 0, Some(&part))
            };
        })?;
        // Where nothing moves, a picture now and then is enough.
        let since = last.map_or(i64::MAX, |l| at - l);
        if fresh && since > lasts / 2 || since > SECOND / 2 {
            if film.picture(&gpu, &latest, at, lasts)? {
                fresh = false;
            }
            last = Some(at);
        }
        if with_sound {
            for (ear, name) in [
                (&mut sound.plays, "what the PC plays"),
                (&mut sound.microphone, "the microphone"),
            ] {
                if let Some(e) = ear.as_mut().and_then(Ear::failed) {
                    let why = if crate::elevation::denied(&e) {
                        "Windows does not let apps use it".into()
                    } else {
                        e.message()
                    };
                    say(format!("Without {name}: {}", why.trim()));
                    *ear = None;
                }
            }
            sound.write(&film, at, false)?;
        }
        if looked.elapsed() > Duration::from_secs(2) {
            looked = Instant::now();
            if full() {
                say("It ended: the drive is nearly full".into());
                return Ok(false);
            }
        }
        Ok(!matches!(what, What::Window(h) if !h.is_window()))
    };
    let failed = loop {
        if shared.stop.load(Ordering::Relaxed) {
            break None;
        }
        match on() {
            Ok(true) => {}
            Ok(false) => break None,
            Err(e) => break Some(e),
        }
    };
    drop(eye);
    let at = shared.long.load(Ordering::Relaxed).max(1);
    // The last picture stays until the end.
    let mut end = || {
        if last.is_none_or(|l| at > l + lasts / 2) {
            film.picture(&gpu, &latest, at, lasts)?;
        }
        if with_sound {
            sound.write(&film, at, true)?;
        }
        Ok(())
    };
    let ended = end();
    drop(sound);
    match failed {
        None => ended.and(film.finish()),
        // What was filmed before that.
        Some(e) if last.is_some() => {
            film.finish()?;
            say(format!("It ended early: {}", e.message().trim()));
            Ok(())
        }
        Some(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_sound() {
        assert_eq!(film_size(1921, 1081), (1920, 1080));
        assert_eq!(film_size(5120, 1440), (4096, 1152));
        assert_eq!(film_size(3, 3), (64, 64));
        assert_eq!(bitrate(320, 240, 30), 2_000_000);
        let (mut a, mut b) = (
            VecDeque::from([1, 2, 30_000]),
            VecDeque::from([1, 1, 30_000]),
        );
        assert_eq!(mix(&mut a, &mut b, 2), [2, 3, i16::MAX, 0]);
    }

    /// Encodes made-up pictures and silence with this PC's encoder into a temporary file.
    /// Nothing of the screen is seen.
    #[test]
    #[ignore]
    fn encodes() {
        let _com = crate::com::init_mta().unwrap();
        crate::decode::start().unwrap();
        let path = std::env::temp_dir().join(format!("crow-film-{}.mp4", std::process::id()));
        let gpu = Gpu::new().unwrap();
        for hardware in [true, false] {
            let size = (642, 480);
            let film = Film::new(&path, &gpu, size, 30, true, hardware).unwrap();
            let (t, v) = gpu.picture(size.0, size.1).unwrap();
            let mut left_out = 0;
            for i in 0..60i64 {
                let c = [i as f32 / 60.0, 0.2, 0.6, 1.0];
                // SAFETY: live context and view of the same device.
                unsafe { gpu.context.ClearRenderTargetView(&v, &c) };
                let (at, lasts) = (i * SECOND / 30, SECOND / 30);
                left_out += usize::from(!film.picture(&gpu, &t, at, lasts).unwrap());
                film.sound(&vec![0i16; RATE / 30 * 2], at).unwrap();
            }
            film.finish().unwrap();
            let d = crate::decode::Decoder::open(&path).unwrap();
            let long = std::fs::metadata(&path).unwrap().len();
            println!(
                "hardware {hardware}: {} s, {long} bytes, {left_out} left out",
                d.seconds
            );
            assert!((d.seconds - 2.0).abs() < 0.2);
            assert!(long > 3000);
            drop(d);
            let _ = std::fs::remove_file(&path);
        }
    }

    /// Films a window of our own that is on no display, without sound.
    #[test]
    #[ignore]
    fn films_a_window() {
        use crate::{Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};
        struct Nothing;
        impl WindowHandler for Nothing {
            fn on_message(&mut self, _: Win, _: Msg) -> Option<isize> {
                None
            }
        }
        let _com = crate::com::init_sta().unwrap();
        let class = WindowClass::register("CrowShell.Test.Filming").unwrap();
        let o = WindowOptions {
            title: "test".into(),
            kind: WindowKind::Dock,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let w = Window::create(&class, &o, Box::new(Nothing)).unwrap();
        let at = PxRect {
            left: -20_000,
            top: -20_000,
            right: -19_600,
            bottom: -19_700,
        };
        w.win().place(at, false);
        w.win().set_visible(true);
        let path = std::env::temp_dir().join(format!("crow-window-{}.mp4", std::process::id()));
        let options = Options {
            rate: 30,
            sound: false,
            microphone: false,
            pointer: false,
        };
        let f = Filming::start(What::Window(w.win().hwnd()), options, &path).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let long = f.seconds();
        let what = f.note();
        f.stop().unwrap();
        drop(w);
        let bytes = std::fs::metadata(&path).unwrap().len();
        let _ = std::fs::remove_file(&path);
        println!("{long} s, {bytes} bytes, without {what:?}");
        assert!(long > 0.3 && bytes > 500);
    }
}
