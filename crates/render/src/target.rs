//! What windows are drawn with: a Direct3D 11 device per thread, and Direct2D targets on it.
//!
//! - **Software**: the WARP device, kept to the calling thread. It draws into a GDI-compatible
//!   texture, which is copied to the window (`BitBlt`, or `UpdateLayeredWindow` for shaped
//!   ones; both keep the alpha that glass and Mica show through). Next to Direct2D's own
//!   software targets (WARP underneath, too) this takes less CPU and memory, and no worker
//!   threads (`docs/measurements/2026-12-10-app-windows.md`).
//! - **Hardware**: the GPU, presenting through a blt-model swap chain, which keeps the alpha
//!   as well. Falls back to software when there is no usable GPU.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/direct2d/devices-and-device-contexts>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d3d11/nf-d3d11-d3d11createdevice>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ne-d3d11-d3d11_create_device_flag>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-idxgisurface1-getdc>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgifactory2-createswapchainforhwnd>

use core::cell::RefCell;
use core::mem::ManuallyDrop;
use std::rc::{Rc, Weak};

use crow_win32::Win;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HMODULE};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_U, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_MAP_OPTIONS_READ, D2D1_TEXT_ANTIALIAS_MODE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_RESOURCE_MISC_GDI_COMPATIBLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext,
};
use windows::Win32::Graphics::DirectWrite::IDWriteRenderingParams;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_MWA_NO_ALT_ENTER,
    DXGI_MWA_NO_WINDOW_CHANGES, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_DISCARD, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIDevice1, IDXGIDevice3, IDXGIFactory2, IDXGISurface, IDXGISurface1, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::HDC;
use windows::core::Interface;

use crate::{Backend, Canvas, Color, Rect, Renderer, Result, next_target_id, premultiplied_bgra};

/// The Direct3D device windows draw with and its Direct2D side.
pub(crate) struct Device {
    /// Tells the bitmaps of one device from another's.
    id: u64,
    pub backend: Backend,
    pub d3d: ID3D11Device,
    d2d: ID2D1Device,
}

impl Device {
    fn new(factory: &ID2D1Factory1, backend: Backend) -> Result<Self> {
        let driver = match backend {
            Backend::Hardware => D3D_DRIVER_TYPE_HARDWARE,
            Backend::Software => D3D_DRIVER_TYPE_WARP,
        };
        // Everything happens on the window's thread. Without the last flag WARP starts a
        // thread for every processor and spends more CPU time on the same frame.
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT
            | D3D11_CREATE_DEVICE_SINGLETHREADED
            | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
        let mut d3d = None;
        // SAFETY: no adapter and no software module (both chosen by the driver type); the
        // out-pointer outlives the call; the interfaces are released on drop.
        unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            let d3d: ID3D11Device = d3d.ok_or_else(crow_win32::Error::empty)?;
            let dxgi: IDXGIDevice1 = d3d.cast()?;
            let _ = dxgi.SetMaximumFrameLatency(1);
            let d2d = factory.CreateDevice(&dxgi)?;
            let id = next_target_id();
            Ok(Self {
                id,
                backend,
                d3d,
                d2d,
            })
        }
    }

    /// A GDI-compatible texture to draw into.
    fn texture(&self, (w, h): (u32, u32)) -> Result<IDXGISurface> {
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
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32,
        };
        let mut t = None;
        // SAFETY: live device; `desc` and the out-pointer outlive the call.
        unsafe { self.d3d.CreateTexture2D(&desc, None, Some(&mut t))? };
        t.ok_or_else(crow_win32::Error::empty)?.cast()
    }

    fn swap_chain(&self, win: Win, (w, h): (u32, u32)) -> Result<IDXGISwapChain1> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 1,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            ..Default::default()
        };
        let hwnd = win.hwnd().raw();
        // SAFETY: live device and our own window; `desc` outlives the call. DXGI would
        // otherwise watch the window for Alt+Enter.
        unsafe {
            let dxgi: IDXGIDevice1 = self.d3d.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let chain = factory.CreateSwapChainForHwnd(&self.d3d, hwnd, &desc, None, None)?;
            let _ = factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            Ok(chain)
        }
    }
}

/// Makes a device of the GPU's, which loads its driver into the process, and is all it is for.
pub(crate) fn load_driver() -> Option<ID3D11Device> {
    let mut d3d = None;
    // SAFETY: no adapter and no software module; the out-pointer outlives the call; the
    // interface is released on drop.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )
    }
    .ok()?;
    d3d
}

impl Device {
    /// Frames for the window manager to compose, see-through where they are.
    fn composed(&self, (w, h): (u32, u32)) -> Result<IDXGISwapChain1> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        // SAFETY: live device; `desc` outlives the call.
        unsafe {
            let dxgi: IDXGIDevice1 = self.d3d.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            factory.CreateSwapChainForComposition(&self.d3d, &desc, None)
        }
    }
}

thread_local! {
    /// This thread's devices while anything draws with them, hardware and software: all its
    /// windows share one.
    static DEVICES: RefCell<[Weak<Device>; 2]> = Default::default();
    /// The software device, where what is drawn with it comes and goes. (Not let go of when the
    /// thread ends: Direct3D may be gone by then.)
    static KEPT: RefCell<Option<ManuallyDrop<Rc<Device>>>> = const { RefCell::new(None) };
}

fn slot(backend: Backend) -> usize {
    match backend {
        Backend::Hardware => 0,
        Backend::Software => 1,
    }
}

fn device(r: &Renderer, backend: Backend) -> Result<Rc<Device>> {
    let shared = DEVICES.with(|d| d.borrow()[slot(backend)].upgrade());
    if let Some(d) = shared {
        return Ok(d);
    }
    let d = Rc::new(Device::new(&r.d2d.cast()?, backend)?);
    DEVICES.with(|all| all.borrow_mut()[slot(backend)] = Rc::downgrade(&d));
    Ok(d)
}

/// After this long without a frame, the thread's software device gives back what it only
/// keeps to draw the next one sooner.
const REST_MS: u32 = 300;

/// Has the software device of this thread give back the memory it keeps for later, as it does
/// by itself when nothing was drawn for a moment: 2 MB after a small frame, 5 or more after a
/// window full of things. The next frame takes a fraction of a millisecond longer.
/// <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_3/nf-dxgi1_3-idxgidevice3-trim>
pub fn rest() {
    crate::copies::release_unseen();
    let Some(d) = DEVICES.with(|d| d.borrow()[slot(Backend::Software)].upgrade()) else {
        return;
    };
    let again = crate::layered::put_by();
    if again.is_some() && KEPT.with_borrow(Option::is_none) {
        // Making another for the next frame would take longer than drawing it.
        KEPT.set(Some(ManuallyDrop::new(d.clone())));
    }
    // SAFETY: a live device, used only on this thread, between frames.
    unsafe {
        // What Direct2D made for things that aren't drawn any more (pictures made smaller
        // well take 2 MB): not what the last frame needed.
        d.d2d.ClearResources(3000);
        // What was let go of is only freed by this.
        if let Ok(c) = d.d3d.GetImmediateContext() {
            c.Flush();
        }
        if let Ok(d) = d.d3d.cast::<IDXGIDevice3>() {
            d.Trim();
        }
    }
    match again {
        Some(ms) => crow_win32::msg::when_quiet(ms, rest),
        None => crow_win32::msg::not_when_quiet(),
    }
    crow_win32::trace::mark("at rest");
}

/// Whether drawing failed because the device is gone (the driver was updated or reset). The
/// next target made then gets a new one.
pub(crate) fn lost(e: &crow_win32::Error) -> bool {
    let lost = [
        D2DERR_RECREATE_TARGET,
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
    ]
    .contains(&e.code());
    if lost {
        KEPT.set(None);
        DEVICES.with(|d| *d.borrow_mut() = Default::default());
    }
    lost
}

/// Where a frame goes.
pub(crate) enum Output {
    /// A texture copied to the window, and its size (it may be larger than the window).
    Copy(IDXGISurface1, (u32, u32)),
    Chain(IDXGISwapChain1),
}

/// Something to draw frames on.
pub(crate) struct Target {
    pub device: Rc<Device>,
    context: ID2D1DeviceContext,
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    /// In software: where drawing waits ([`Canvas::in_pieces`]).
    queue: Option<ID3D11DeviceContext>,
    pub output: Output,
    pub size: (u32, u32),
    pub dpi: u32,
    /// The texture holds the last frame.
    pub kept: bool,
}

/// Texture sizes are rounded up to this, so resizing a window does not make a new one for
/// every pixel.
const STEP: u32 = 128;

fn roomy((w, h): (u32, u32)) -> (u32, u32) {
    (w.next_multiple_of(STEP), h.next_multiple_of(STEP))
}

impl Target {
    /// A target for an ordinary window.
    pub fn of_window(
        r: &Renderer,
        win: Win,
        backend: Backend,
        size: (u32, u32),
        dpi: u32,
    ) -> Result<Self> {
        if backend == Backend::Hardware
            && let Ok(d) = device(r, backend)
        {
            let chain = Output::Chain(d.swap_chain(win, size)?);
            return Self::new(d, chain, size, dpi);
        }
        Self::texture(r, size, dpi)
    }

    /// A target for a window that is composed ([`crate::Composed`]): drawn by the GPU, or in
    /// software where there is none.
    pub fn composed(r: &Renderer, size: (u32, u32), dpi: u32) -> Result<Self> {
        let d = device(r, Backend::Hardware).or_else(|_| device(r, Backend::Software))?;
        let chain = Output::Chain(d.composed(size)?);
        Self::new(d, chain, size, dpi)
    }

    /// A texture, drawn in software.
    pub fn texture(r: &Renderer, size: (u32, u32), dpi: u32) -> Result<Self> {
        let d = device(r, Backend::Software)?;
        let texture = Output::Copy(d.texture(roomy(size))?.cast()?, roomy(size));
        Self::new(d, texture, size, dpi)
    }

    fn new(device: Rc<Device>, output: Output, size: (u32, u32), dpi: u32) -> Result<Self> {
        // SAFETY: live device and context. Grayscale text antialiasing is required on targets
        // with an alpha channel; ClearType assumes an opaque background.
        let (context, brush) = unsafe {
            let c = device
                .d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            c.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let b = c.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?;
            (c, b)
        };
        let queue = match device.backend {
            // SAFETY: live device.
            Backend::Software => Some(unsafe { device.d3d.GetImmediateContext()? }),
            Backend::Hardware => None,
        };
        let mut t = Self {
            rt: context.cast()?,
            device,
            context,
            brush,
            queue,
            output,
            size,
            dpi,
            kept: false,
        };
        t.bind()?;
        Ok(t)
    }

    /// Points the context at the output's pixels.
    fn bind(&mut self) -> Result<()> {
        self.kept = false;
        let dpi = self.dpi as f32;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: premultiplied_bgra(),
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        // SAFETY: live objects of one device; `props` outlives the call; the context holds its
        // own reference to the bitmap.
        unsafe {
            let pixels: IDXGISurface = match &self.output {
                Output::Copy(s, _) => s.cast()?,
                Output::Chain(c) => c.GetBuffer(0)?,
            };
            let bitmap = self
                .context
                .CreateBitmapFromDxgiSurface(&pixels, Some(&props))?;
            self.context.SetTarget(&bitmap);
            self.context.SetDpi(dpi, dpi);
        }
        Ok(())
    }

    /// Follows the window's size and DPI.
    pub fn fit(&mut self, size: (u32, u32), dpi: u32) -> Result<()> {
        if (self.size, self.dpi) == (size, dpi) {
            return Ok(());
        }
        let resized = self.size != size;
        (self.size, self.dpi) = (size, dpi);
        self.kept = false;
        // SAFETY: live context; the old pixels must be let go of before they are replaced.
        unsafe { self.context.SetTarget(None) };
        match &mut self.output {
            Output::Copy(s, room) if *room != roomy(size) => {
                *s = self.device.texture(roomy(size))?.cast()?;
                *room = roomy(size);
            }
            Output::Chain(c) if resized => {
                // SAFETY: no reference to the buffers is left (the target was let go above).
                unsafe {
                    c.ResizeBuffers(
                        0,
                        size.0,
                        size.1,
                        DXGI_FORMAT_UNKNOWN,
                        DXGI_SWAP_CHAIN_FLAG(0),
                    )?
                };
            }
            _ => {}
        }
        self.bind()
    }

    /// Draws a frame on a canvas `canvas` DIPs in size, by default the target's. Only what is
    /// in `clip` changes.
    pub fn frame(
        &mut self,
        canvas: Option<(f32, f32)>,
        clip: Option<Rect>,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<()> {
        self.kept = false;
        let dips = |px: u32| crow_win32::dpi::to_dips(px as i32, self.dpi);
        let size = canvas.unwrap_or((dips(self.size.0), dips(self.size.1)));
        let mut c = Canvas::new(&self.rt, &self.brush, self.device.id, size);
        if let Some(q) = &self.queue {
            c = c.in_pieces(q);
        }
        // SAFETY: live target; BeginDraw/EndDraw and the clip are paired because `f` cannot
        // unwind.
        unsafe {
            self.rt.BeginDraw();
            if let Some(r) = clip {
                self.rt
                    .PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
            }
        }
        f(&mut c);
        c.set_origin(0.0, 0.0);
        // SAFETY: as above.
        unsafe {
            if clip.is_some() {
                self.rt.PopAxisAlignedClip();
            }
            self.rt.EndDraw(None, None)?;
        }
        self.kept = matches!(self.output, Output::Copy(..));
        crate::copies::framed();
        if self.device.backend == Backend::Software {
            crow_win32::msg::when_quiet(REST_MS, rest);
        }
        Ok(())
    }

    /// How text is smoothed from now on.
    pub fn smooth_text(&self, mode: D2D1_TEXT_ANTIALIAS_MODE, params: &IDWriteRenderingParams) {
        // SAFETY: live context and parameters, between frames.
        unsafe {
            self.context.SetTextAntialiasMode(mode);
            self.context.SetTextRenderingParams(params);
        }
    }

    /// The pixels of the frame just drawn, row after row (premultiplied BGRA).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/d2d1_1/nf-d2d1_1-id2d1bitmap1-map>
    pub fn pixels(&self) -> Result<Vec<u8>> {
        let (w, h) = self.size;
        let dpi = self.dpi as f32;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: premultiplied_bgra(),
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let size = D2D_SIZE_U {
            width: w,
            height: h,
        };
        let row = w as usize * 4;
        let mut data = Vec::with_capacity(row * h as usize);
        // SAFETY: live objects of one device; `props` outlives the call; a mapped bitmap is
        // `h` rows of `pitch` bytes, at least `row`, until it is unmapped.
        unsafe {
            let from = self.context.GetTarget()?;
            let from: ID2D1Bitmap1 = from.cast()?;
            let copy = self.context.CreateBitmap(size, None, 0, &props)?;
            let part = D2D_RECT_U {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            copy.CopyFromBitmap(None, &from, Some(&part))?;
            let m = copy.Map(D2D1_MAP_OPTIONS_READ)?;
            for y in 0..h as usize {
                let at = m.bits.add(y * m.pitch as usize);
                data.extend_from_slice(core::slice::from_raw_parts(at, row));
            }
            copy.Unmap()?;
        }
        Ok(data)
    }

    /// Runs `f` with a DC of the texture's pixels (premultiplied BGRA).
    pub fn with_dc<R>(&self, f: impl FnOnce(HDC) -> Result<R>) -> Result<R> {
        let Output::Copy(s, _) = &self.output else {
            return Err(crow_win32::Error::empty());
        };
        // SAFETY: the surface is GDI-compatible and nothing is being drawn on it; the DC is
        // released after `f`, which cannot unwind.
        unsafe {
            let dc = s.GetDC(false)?;
            let r = f(dc);
            s.ReleaseDC(None)?;
            r
        }
    }
}
