//! The graphics card as FFmpeg's decoding device: the same Direct3D 11 device that shows the
//! pictures, so a decoded picture is drawn from where it was decoded, without a copy.
//! FFmpeg's calls on the device's context and ours are kept apart by the device's own lock
//! (`ID3D11Multithread`), which both take.
//!
//! - <https://ffmpeg.org/doxygen/trunk/structAVD3D11VADeviceContext.html>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d3d11_4/nn-d3d11_4-id3d11multithread>

use core::ffi::c_void;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_DECODER, D3D11_BIND_SHADER_RESOURCE, ID3D11Device, ID3D11Multithread,
};
use windows::core::Interface;

use super::*;

/// `AVD3D11VADeviceContext` (libavutil/hwcontext_d3d11va.h, FFmpeg 9.1), which the bindings
/// leave out so that they need no Windows headers. Interfaces are raw pointers.
#[repr(C)]
struct D3D11DeviceContext {
    device: *mut c_void,
    device_context: *mut c_void,
    video_device: *mut c_void,
    video_context: *mut c_void,
    lock: Option<unsafe extern "C" fn(*mut c_void)>,
    unlock: Option<unsafe extern "C" fn(*mut c_void)>,
    lock_ctx: *mut c_void,
    bind_flags: u32,
    misc_flags: u32,
}

unsafe extern "C" fn lock(ctx: *mut c_void) {
    // SAFETY: `ctx` is the reference to the device's `ID3D11Multithread` that the device
    // context holds until it is freed (`free`).
    if let Some(m) = unsafe { ID3D11Multithread::from_raw_borrowed(&ctx) } {
        // SAFETY: a live interface.
        unsafe { m.Enter() };
    }
}

unsafe extern "C" fn unlock(ctx: *mut c_void) {
    // SAFETY: as in `lock`.
    if let Some(m) = unsafe { ID3D11Multithread::from_raw_borrowed(&ctx) } {
        // SAFETY: a live interface, entered by `lock` on this thread.
        unsafe { m.Leave() };
    }
}

/// Lets go of the lock's reference when FFmpeg frees the device context.
unsafe extern "C" fn free(ctx: *mut AVHWDeviceContext) {
    // SAFETY: the device context this callback was set on; its `hwctx` is FFmpeg's D3D11
    // one, whose `lock_ctx` holds a reference of ours (taken in `HwDevice::new`).
    unsafe {
        let d = (*ctx).hwctx as *mut D3D11DeviceContext;
        let m = core::mem::replace(&mut (*d).lock_ctx, core::ptr::null_mut());
        if !m.is_null() {
            drop(ID3D11Multithread::from_raw(m));
        }
    }
}

/// FFmpeg's reference to a Direct3D 11 device (`AVBufferRef` of an `AVHWDeviceContext`).
pub struct HwDevice(*mut AVBufferRef);

// SAFETY: the reference is counted with atomics, and the device is used under its lock.
unsafe impl Send for HwDevice {}
// SAFETY: as above; nothing changes it after it is made.
unsafe impl Sync for HwDevice {}

impl HwDevice {
    /// FFmpeg's device for `device`, whose pictures can also be read by shaders.
    pub(crate) fn new(device: &ID3D11Device) -> Result<Self> {
        let a = api()?;
        let mt: ID3D11Multithread = device
            .cast()
            .map_err(|e| Error::new(format!("no device lock: {e}")))?;
        // SAFETY: plain calls.
        let _ = unsafe { mt.SetMultithreadProtected(true) };
        // SAFETY: the buffer holds a device context of the D3D11 kind, whose `hwctx` is laid
        // out as `D3D11DeviceContext`; FFmpeg releases the device reference handed over, and
        // `free` the lock's; on failure the buffer is unreferenced (which calls `free`).
        unsafe {
            let mut buf = (a.av_hwdevice_ctx_alloc)(AV_HWDEVICE_TYPE_D3D11VA);
            if buf.is_null() {
                return Err(Error::new("out of memory"));
            }
            let ctx = (*buf).data as *mut AVHWDeviceContext;
            let d = (*ctx).hwctx as *mut D3D11DeviceContext;
            (*d).device = device.clone().into_raw();
            (*d).lock = Some(lock);
            (*d).unlock = Some(unlock);
            (*d).lock_ctx = mt.into_raw();
            (*d).bind_flags = (D3D11_BIND_DECODER.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            (*ctx).free = Some(free);
            let r = (a.av_hwdevice_ctx_init)(buf);
            if r < 0 {
                (a.av_buffer_unref)(&mut buf);
                return Err(Error::of(r));
            }
            Ok(Self(buf))
        }
    }

    pub(crate) fn raw(&self) -> *mut AVBufferRef {
        self.0
    }
}

impl Clone for HwDevice {
    fn clone(&self) -> Self {
        let a = api().expect("loaded when made");
        // SAFETY: a live reference; the new one is ours.
        Self(unsafe { (a.av_buffer_ref)(self.0) })
    }
}

impl Drop for HwDevice {
    fn drop(&mut self) {
        if let Ok(a) = api() {
            // SAFETY: our own reference, given up once.
            unsafe { (a.av_buffer_unref)(&mut self.0) };
        }
    }
}

/// The texture and the index in it of a picture on the graphics card, and its size there.
pub struct OnCard {
    /// A borrowed `ID3D11Texture2D`, alive as long as the frame.
    pub texture: *mut c_void,
    pub index: u32,
    /// `AV_PIX_FMT_NV12` or `AV_PIX_FMT_P010` (or another `sw_format`).
    pub format: i32,
}

impl Frame {
    pub(crate) fn on_card(&self) -> Option<OnCard> {
        if !self.on_gpu() {
            return None;
        }
        let f = self.get();
        let frames = f.hw_frames_ctx;
        if frames.is_null() || f.data[0].is_null() {
            return None;
        }
        // SAFETY: a frame of the D3D11 format names its texture in `data[0]` and the index
        // in `data[1]`; its frames context says the format in memory.
        unsafe {
            let fc = (*frames).data as *const AVHWFramesContext;
            Some(OnCard {
                texture: f.data[0].cast(),
                index: f.data[1] as usize as u32,
                format: (*fc).sw_format,
            })
        }
    }
}
