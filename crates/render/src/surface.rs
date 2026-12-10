//! A normal window drawn by Direct2D on a Direct3D 11 device.
//!
//! - **Software**: the WARP device, kept to the calling thread. It draws into one GDI-compatible
//!   texture, which is copied to the window with `BitBlt`. Next to a software
//!   `ID2D1HwndRenderTarget` (also WARP underneath) this takes a third less CPU per frame, less
//!   than half the memory and no worker threads
//!   (`docs/measurements/2026-12-10-app-windows.md`). The texture
//!   keeps its contents, so [`Surface::draw_part`] can draw and copy only what changed.
//! - **Hardware**: the GPU, presenting through a blt-model swap chain, which keeps the alpha
//!   that Mica shows through. Falls back to software when there is no usable GPU.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/direct2d/devices-and-device-contexts>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d3d11/nf-d3d11-d3d11createdevice>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ne-d3d11-d3d11_create_device_flag>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-idxgisurface1-getdc>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgifactory2-createswapchainforhwnd>

use std::rc::Rc;

use crow_win32::Win;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HMODULE, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_RESOURCE_MISC_GDI_COMPATIBLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_MWA_NO_ALT_ENTER,
    DXGI_MWA_NO_WINDOW_CHANGES, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice1,
    IDXGIDevice3, IDXGIFactory2, IDXGISurface, IDXGISurface1, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{BitBlt, GetDC, ReleaseDC, SRCCOPY};
use windows::core::Interface;

use crate::{
    Backend, Canvas, Color, Frame, Rect, Renderer, Result, next_target_id, premultiplied_bgra,
};

/// The Direct3D device windows draw with and its Direct2D side.
pub(crate) struct Device {
    backend: Backend,
    d3d: ID3D11Device,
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
            Ok(Self { backend, d3d, d2d })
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

impl Renderer {
    /// The device for `backend`, shared by this renderer's windows while any of them has it.
    fn device(&self, backend: Backend) -> Result<Rc<Device>> {
        let mut shared = self.device.borrow_mut();
        if let Some(d) = shared.upgrade().filter(|d| d.backend == backend) {
            return Ok(d);
        }
        let d = Rc::new(Device::new(&self.d2d.cast()?, backend)?);
        *shared = Rc::downgrade(&d);
        Ok(d)
    }
}

/// Where a frame goes.
enum Output {
    /// A texture copied to the window, and its size (it may be larger than the window).
    Copy(IDXGISurface1, (u32, u32)),
    Chain(IDXGISwapChain1),
}

struct Target {
    id: u64,
    device: Rc<Device>,
    context: ID2D1DeviceContext,
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    /// In software: where drawing waits ([`Canvas::in_pieces`]).
    queue: Option<ID3D11DeviceContext>,
    output: Output,
    size: (u32, u32),
    dpi: u32,
    /// The texture holds the last frame.
    kept: bool,
}

/// Texture sizes are rounded up to this, so resizing a window does not make a new one for
/// every pixel.
const STEP: u32 = 128;

fn roomy((w, h): (u32, u32)) -> (u32, u32) {
    (w.next_multiple_of(STEP), h.next_multiple_of(STEP))
}

impl Target {
    fn new(r: &Renderer, win: Win, backend: Backend, size: (u32, u32), dpi: u32) -> Result<Self> {
        let device = match r.device(backend) {
            Err(_) if backend == Backend::Hardware => r.device(Backend::Software)?,
            d => d?,
        };
        let output = match device.backend {
            Backend::Hardware => Output::Chain(device.swap_chain(win, size)?),
            Backend::Software => Output::Copy(device.texture(roomy(size))?.cast()?, roomy(size)),
        };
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
            id: next_target_id(),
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
    fn fit(&mut self, size: (u32, u32), dpi: u32) -> Result<()> {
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

    /// Shows the part `px` of the frame just drawn.
    fn present(&mut self, win: Win, px: RECT) -> Result<()> {
        match &self.output {
            // SAFETY: Direct2D has finished drawing (EndDraw); the surface is GDI-compatible;
            // every DC is released.
            Output::Copy(s, _) => unsafe {
                let from = s.GetDC(false)?;
                let hwnd = win.hwnd().raw();
                let to = GetDC(Some(hwnd));
                let (w, h) = (px.right - px.left, px.bottom - px.top);
                let r = BitBlt(
                    to,
                    px.left,
                    px.top,
                    w,
                    h,
                    Some(from),
                    px.left,
                    px.top,
                    SRCCOPY,
                );
                ReleaseDC(Some(hwnd), to);
                s.ReleaseDC(None)?;
                r?;
                self.kept = true;
                Ok(())
            },
            // SAFETY: live swap chain; waits for the display's refresh, as a window should.
            Output::Chain(c) => unsafe { c.Present(1, DXGI_PRESENT(0)).ok() },
        }
    }
}

/// Drawing state for one window.
pub struct Surface {
    win: Win,
    backend: Backend,
    target: Option<Target>,
    frames: u64,
    /// `CROWSHELL_TRACE_FRAMES` is set: each frame is reported on stderr.
    trace: bool,
}

impl Surface {
    pub fn new(win: Win, backend: Backend) -> Self {
        Self {
            win,
            backend,
            target: None,
            frames: 0,
            trace: std::env::var_os("CROWSHELL_TRACE_FRAMES").is_some(),
        }
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// Frames presented since creation. A static UI must not increase this.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Lets go of everything to draw with; the next frame makes it again. For windows that are
    /// minimized: most of what such a process keeps in memory is this. Images drawn in the
    /// window hold on to it too, until their own [`crate::Image::release`].
    pub fn release(&mut self) {
        self.trim();
        self.target = None;
    }

    /// Has the graphics driver give back memory it keeps for later (old buffers of a window
    /// that was resized, uploads): hundreds of megabytes after a while. For when a window
    /// drawn by the GPU comes to rest; the next frame takes a little longer.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_3/nf-dxgi1_3-idxgidevice3-trim>
    pub fn trim(&mut self) {
        if let Some(t) = &self.target
            && t.device.backend == Backend::Hardware
            && let Ok(d) = t.device.d3d.cast::<IDXGIDevice3>()
        {
            // SAFETY: live device, between frames.
            unsafe { d.Trim() };
        }
    }

    /// Draws one frame, and with `CROWSHELL_TRACE_FRAMES` set reports on stderr when it was
    /// shown and how long it took to draw (for `docs/measurements`). Call only from
    /// `WM_PAINT`, inside [`Win::paint`].
    pub fn draw(&mut self, r: &Renderer, f: impl FnOnce(&mut Canvas<'_>)) -> Result<Frame> {
        self.draw_part(r, None, |c, _| f(c))
    }

    /// [`Surface::draw`] when only `part` (in DIPs) of the last frame changed: the rest is
    /// kept where the backend can. `f` gets the rectangle to draw again (the whole window when
    /// nothing was kept); drawing is clipped to it.
    pub fn draw_part(
        &mut self,
        r: &Renderer,
        part: Option<Rect>,
        f: impl FnOnce(&mut Canvas<'_>, Rect),
    ) -> Result<Frame> {
        let (w, h) = self.win.client_size_px();
        if w == 0 || h == 0 {
            return Ok(Frame::Empty);
        }
        let started = self.trace.then(std::time::Instant::now);
        let dpi = self.win.dpi();
        let drawn = match &mut self.target {
            Some(t) => t.fit((w, h), dpi),
            None => {
                Target::new(r, self.win, self.backend, (w, h), dpi).map(|t| self.target = Some(t))
            }
        };
        let drawn = drawn.and_then(|()| match &mut self.target {
            Some(t) => paint(t, self.win, part, f),
            None => Ok(()),
        });
        match drawn {
            Ok(()) => {
                self.frames += 1;
                if let Some(s) = started {
                    eprintln!(
                        "frame {} at {:.1} ms, drawn in {:.2} ms",
                        self.frames,
                        crow_win32::process::age_ms(),
                        s.elapsed().as_secs_f64() * 1000.0
                    );
                }
                Ok(Frame::Presented)
            }
            Err(e)
                if [
                    D2DERR_RECREATE_TARGET,
                    DXGI_ERROR_DEVICE_REMOVED,
                    DXGI_ERROR_DEVICE_RESET,
                ]
                .contains(&e.code()) =>
            {
                self.target = None;
                *r.device.borrow_mut() = Default::default();
                Ok(Frame::DeviceLost)
            }
            Err(e) => {
                self.target = None;
                Err(e)
            }
        }
    }
}

fn paint(
    t: &mut Target,
    win: Win,
    part: Option<Rect>,
    f: impl FnOnce(&mut Canvas<'_>, Rect),
) -> Result<()> {
    let (w, h) = t.size;
    let k = t.dpi as f32 / crow_win32::dpi::BASE_DPI as f32;
    let whole = RECT {
        left: 0,
        top: 0,
        right: w as i32,
        bottom: h as i32,
    };
    // The changed part, out to whole pixels.
    let px = match part {
        Some(p) if t.kept => RECT {
            left: ((p.x * k).floor() as i32).clamp(0, whole.right),
            top: ((p.y * k).floor() as i32).clamp(0, whole.bottom),
            right: ((p.right() * k).ceil() as i32).clamp(0, whole.right),
            bottom: ((p.bottom() * k).ceil() as i32).clamp(0, whole.bottom),
        },
        _ => whole,
    };
    if px.left >= px.right || px.top >= px.bottom {
        return Ok(());
    }
    let area = Rect::new(
        px.left as f32 / k,
        px.top as f32 / k,
        (px.right - px.left) as f32 / k,
        (px.bottom - px.top) as f32 / k,
    );
    let clip = D2D_RECT_F {
        left: area.x,
        top: area.y,
        right: area.right(),
        bottom: area.bottom(),
    };
    let mut canvas = Canvas::new(&t.rt, &t.brush, t.id, (w as f32 / k, h as f32 / k));
    if let Some(q) = &t.queue {
        canvas = canvas.in_pieces(q);
    }
    // SAFETY: live target; BeginDraw/EndDraw and the clip are paired because `f` cannot unwind.
    unsafe {
        t.rt.BeginDraw();
        t.rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
    }
    f(&mut canvas, area);
    canvas.set_origin(0.0, 0.0);
    // SAFETY: as above.
    unsafe {
        t.rt.PopAxisAlignedClip();
        t.rt.EndDraw(None, None)?;
    }
    t.present(win, px)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crow_win32::{Msg, Window, WindowClass, WindowHandler, WindowOptions};
    use windows::Win32::Graphics::Gdi::GetPixel;

    struct Nothing;

    impl WindowHandler for Nothing {
        fn on_message(&mut self, _: Win, _: Msg) -> Option<isize> {
            None
        }
    }

    /// A pixel of the last frame, as (red, green, blue).
    fn pixel(s: &Surface, x: i32, y: i32) -> (u8, u8, u8) {
        let Some(Output::Copy(t, _)) = s.target.as_ref().map(|t| &t.output) else {
            panic!("not drawn in software");
        };
        // SAFETY: nothing is being drawn; the DC is released below.
        unsafe {
            let dc = t.GetDC(false).unwrap();
            let c = GetPixel(dc, x, y).0;
            t.ReleaseDC(None).unwrap();
            (c as u8, (c >> 8) as u8, (c >> 16) as u8)
        }
    }

    /// The window is never shown.
    #[test]
    fn a_part_is_drawn_and_the_rest_kept() {
        let class = WindowClass::register("CrowShell.SurfaceTest").unwrap();
        let opts = WindowOptions {
            title: String::new(),
            kind: Default::default(),
            width_dips: 300.0,
            height_dips: 200.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &opts, Box::new(Nothing)).unwrap();
        let r = Renderer::new().unwrap();
        let mut s = Surface::new(window.win(), Backend::Software);
        let red = Color::rgba(255, 0, 0, 1.0);
        let blue = Color::rgba(0, 0, 255, 1.0);
        let part = Rect::new(10.0, 10.0, 50.0, 50.0);
        // Nothing to keep yet: the whole window is asked for.
        let mut asked = Rect::default();
        let f = s.draw_part(&r, Some(part), |c, a| {
            asked = a;
            c.clear(red);
        });
        assert_eq!(f.unwrap(), Frame::Presented);
        assert!(asked.w >= 299.0 && asked.h >= 199.0, "{asked:?}");
        let f = s.draw_part(&r, Some(part), |c, a| {
            asked = a;
            c.clear(blue);
        });
        assert_eq!(f.unwrap(), Frame::Presented);
        assert!(asked.x <= 10.0 && asked.w < 60.0, "{asked:?}");
        let k = window.win().dpi() as f32 / 96.0;
        let at = |x: f32| (x * k) as i32;
        assert_eq!(pixel(&s, at(30.0), at(30.0)), (0, 0, 255));
        assert_eq!(pixel(&s, at(5.0), at(30.0)), (255, 0, 0));
        assert_eq!(pixel(&s, at(30.0), at(65.0)), (255, 0, 0));
        // More than waits in the queue, inside clips.
        let style = r
            .text_style(
                "Segoe UI",
                12.0,
                crate::WEIGHT_NORMAL,
                crate::Align::Leading,
            )
            .unwrap();
        let text: Vec<u16> = "abcdefghij".encode_utf16().collect();
        let f = s.draw(&r, |c| {
            c.clear(red);
            c.clip(Rect::new(0.0, 0.0, 200.0, 100.0), |c| {
                for _ in 0..600 {
                    c.text(&text, &style, Rect::new(100.0, 0.0, 90.0, 20.0), blue);
                }
                c.fill_rect(Rect::new(0.0, 0.0, 300.0, 300.0), blue);
            });
        });
        assert_eq!(f.unwrap(), Frame::Presented);
        assert_eq!(pixel(&s, at(150.0), at(90.0)), (0, 0, 255));
        assert_eq!(pixel(&s, at(150.0), at(110.0)), (255, 0, 0));
        // Another size: drawn whole again.
        window.win().set_rect_px(0, 0, 900, 700);
        s.draw_part(&r, Some(part), |c, a| {
            asked = a;
            c.clear(blue);
        })
        .unwrap();
        assert!(asked.w > 300.0, "{asked:?}");
        assert_eq!(pixel(&s, at(300.0), at(190.0)), (0, 0, 255));
        assert_eq!(s.frames(), 4);
    }
}
