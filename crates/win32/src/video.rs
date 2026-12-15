//! Playing a film in a window: Media Foundation's media engine, which decodes with the
//! graphics card and draws by itself.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/mfmediaengine/nn-mfmediaengine-imfmediaengine>
//! - <https://learn.microsoft.com/en-us/windows/win32/medfound/mf-media-engine-playback-hwnd>

use std::path::Path;

use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11Multithread,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineEx, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
    MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT_CANPLAY,
    MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
    MF_MEDIA_ENGINE_PLAYBACK_HWND, MF_MT_MAJOR_TYPE, MF_SD_LANGUAGE, MF_SD_STREAM_NAME, MFARGB,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFMediaType_Audio,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantToBSTR, PropVariantToGUID};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{BSTR, GUID, IUnknown, Interface, implement};

use crate::{Hwnd, Win};

/// What happened: `wparam` of the message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// Its size and length are known.
    Known,
    CanPlay,
    Ended,
    /// It cannot be played.
    Failed,
}

impl Event {
    const ALL: [Event; 4] = [Event::Known, Event::CanPlay, Event::Ended, Event::Failed];

    pub fn of(wparam: usize) -> Option<Self> {
        Self::ALL.get(wparam).copied()
    }
}

/// Tells a window what happens, from whichever thread it does.
#[implement(IMFMediaEngineNotify)]
struct Notify {
    win: Hwnd,
    msg: u32,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> windows::core::Result<()> {
        let e = match event as i32 {
            e if e == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 => Event::Known,
            e if e == MF_MEDIA_ENGINE_EVENT_CANPLAY.0 => Event::CanPlay,
            e if e == MF_MEDIA_ENGINE_EVENT_ENDED.0 => Event::Ended,
            e if e == MF_MEDIA_ENGINE_EVENT_ERROR.0 => Event::Failed,
            _ => return Ok(()),
        };
        self.win.post(self.msg, e as usize, 0);
        Ok(())
    }
}

/// One of a film's sound tracks.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Track {
    /// Which of the film's streams it is.
    pub stream: u32,
    /// What it is called in the file, or its language ("de"); empty when neither is said.
    pub name: String,
    pub on: bool,
}

/// A film in a window.
pub struct Video {
    engine: IMFMediaEngine,
}

/// The graphics card's decoders; none: the processor decodes.
pub(crate) fn decoders() -> crate::Result<IMFDXGIDeviceManager> {
    let mut d3d: Option<ID3D11Device> = None;
    // SAFETY: no adapter and no software module; out-pointers are locals; the device may be
    // used by several threads, as Media Foundation asks.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )?;
        let d3d = d3d.ok_or_else(crate::Error::empty)?;
        let _ = d3d
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true);
        let (mut token, mut manager) = (0u32, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager: IMFDXGIDeviceManager = manager.ok_or_else(crate::Error::empty)?;
        manager.ResetDevice(&d3d, token)?;
        Ok(manager)
    }
}

impl Video {
    /// Plays into `screen`; `msg` is posted to `tell` when something happens ([`Event::of`]).
    pub fn new(screen: Win, tell: Win, msg: u32) -> crate::Result<Self> {
        crate::decode::start()?;
        let notify: IMFMediaEngineNotify = Notify {
            win: tell.hwnd(),
            msg,
        }
        .into();
        // SAFETY: COM is initialized on this thread; the attributes hold their own
        // references; the window outlives the engine (its owner sees to it).
        unsafe {
            let mut a: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut a, 3)?;
            let a = a.ok_or_else(crate::Error::empty)?;
            a.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify.cast::<IUnknown>()?)?;
            a.SetUINT64(
                &MF_MEDIA_ENGINE_PLAYBACK_HWND,
                screen.hwnd().raw().0 as usize as u64,
            )?;
            if let Ok(m) = decoders() {
                a.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &m.cast::<IUnknown>()?)?;
            }
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            Ok(Self {
                engine: factory.CreateInstance(0, &a)?,
            })
        }
    }

    /// Opens a file; [`Event::Known`] comes when it is.
    pub fn open(&self, path: &Path) -> crate::Result<()> {
        let url = BSTR::from(path.to_string_lossy().as_ref());
        // SAFETY: live engine; the text is copied.
        unsafe { self.engine.SetSource(&url) }
    }

    pub fn play(&self) -> crate::Result<()> {
        // SAFETY: live engine, as below.
        unsafe { self.engine.Play() }
    }

    pub fn pause(&self) -> crate::Result<()> {
        // SAFETY: as above.
        unsafe { self.engine.Pause() }
    }

    pub fn paused(&self) -> bool {
        // SAFETY: as above.
        unsafe { self.engine.IsPaused() }.as_bool()
    }

    pub fn at(&self) -> f64 {
        // SAFETY: as above.
        unsafe { self.engine.GetCurrentTime() }
    }

    /// How long it is; 0 until that is known.
    pub fn seconds(&self) -> f64 {
        // SAFETY: as above.
        let s = unsafe { self.engine.GetDuration() };
        if s.is_finite() { s } else { 0.0 }
    }

    pub fn seek(&self, seconds: f64) -> crate::Result<()> {
        // SAFETY: as above.
        unsafe { self.engine.SetCurrentTime(seconds) }
    }

    pub fn set_volume(&self, v: f64) -> crate::Result<()> {
        // SAFETY: as above.
        unsafe { self.engine.SetVolume(v.clamp(0.0, 1.0)) }
    }

    pub fn set_speed(&self, v: f64) -> crate::Result<()> {
        // SAFETY: as above.
        unsafe { self.engine.SetPlaybackRate(v) }
    }

    /// The film's sound tracks, once it is open.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/mfmediaengine/nf-mfmediaengine-imfmediaengineex-getstreamattribute>
    pub fn tracks(&self) -> Vec<Track> {
        let Ok(e) = self.engine.cast::<IMFMediaEngineEx>() else {
            return Vec::new();
        };
        let text = |stream: u32, what: &GUID| {
            // SAFETY: live engine; the value is cleared when it is dropped.
            let v = unsafe { e.GetStreamAttribute(stream, what) }.ok()?;
            // SAFETY: a live value.
            let s = unsafe { PropVariantToBSTR(&v) }.ok()?;
            let s = String::from_utf16_lossy(&s).trim().to_string();
            (!s.is_empty()).then_some(s)
        };
        // SAFETY: live engine.
        let n = unsafe { e.GetNumberOfStreams() }.unwrap_or(0);
        (0..n)
            .filter(|s| {
                // SAFETY: as above.
                let kind = unsafe {
                    e.GetStreamAttribute(*s, &MF_MT_MAJOR_TYPE)
                        .and_then(|v| PropVariantToGUID(&v))
                };
                kind == Ok(MFMediaType_Audio)
            })
            .map(|stream| {
                let language = text(stream, &MF_SD_LANGUAGE);
                let name = text(stream, &MF_SD_STREAM_NAME);
                Track {
                    stream,
                    name: match (name, language) {
                        (Some(n), Some(l)) => format!("{n} ({l})"),
                        (n, l) => n.or(l).unwrap_or_default(),
                    },
                    // SAFETY: as above.
                    on: unsafe { e.GetStreamSelection(stream) }.is_ok_and(|b| b.as_bool()),
                }
            })
            .collect()
    }

    /// Plays this one of the sound tracks.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/mfmediaengine/nf-mfmediaengine-imfmediaengineex-setstreamselection>
    pub fn choose_track(&self, stream: u32) -> crate::Result<()> {
        let e: IMFMediaEngineEx = self.engine.cast()?;
        for t in self.tracks() {
            // SAFETY: live engine; a stream it said it has.
            unsafe { e.SetStreamSelection(t.stream, t.stream == stream)? };
        }
        // SAFETY: as above.
        unsafe { e.ApplyStreamSelections() }
    }

    /// Width and height of the film.
    pub fn size(&self) -> Option<(u32, u32)> {
        let (mut w, mut h) = (0, 0);
        // SAFETY: as above; out-pointers are locals.
        unsafe {
            self.engine
                .GetNativeVideoSize(Some(&mut w), Some(&mut h))
                .ok()?;
        }
        (w > 0 && h > 0).then_some((w, h))
    }

    /// The window is this large now (pixels); the film is as large as fits, on black.
    pub fn fit(&self, w: u32, h: u32) -> crate::Result<()> {
        let to = RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let black = MFARGB {
            rgbAlpha: 255,
            ..Default::default()
        };
        // SAFETY: as above; the rectangle and color outlive the call.
        unsafe {
            self.engine
                .cast::<IMFMediaEngineEx>()?
                .UpdateVideoStream(None, Some(&to), Some(&black))
        }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: the engine is told to let go of the window and its callback, once.
        let _ = unsafe { self.engine.Shutdown() };
    }
}
