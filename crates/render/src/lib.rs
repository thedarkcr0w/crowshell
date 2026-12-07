//! Direct2D + DirectWrite drawing for HWND surfaces (spec §3).
//!
//! - Drawing happens only inside `WM_PAINT`, so a static surface presents nothing.
//! - Device resources are created lazily and dropped on `D2DERR_RECREATE_TARGET` (GPU reset,
//!   driver update, remote-desktop switch); the next paint recreates them.
//! - [`Backend`] chooses hardware or software rasterization so the cost of loading the GPU
//!   driver into the process can be measured (review B3).
//!
//! - Images (icons) are kept as device-independent WIC bitmaps; each [`Image`] caches the
//!   Direct2D bitmap for the render target that last drew it and rebuilds it after device loss.
//!   WIC needs a COM apartment on the thread (`crow_win32::com::init_sta`).
//!
//! This is the M0 spike API. The retained-mode UI layer (review R3) will sit above it.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU64, Ordering};

use crow_win32::Win;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, E_NOINTERFACE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_HARDWARE, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};

pub use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_NORMAL as WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD as WEIGHT_SEMIBOLD,
};

pub type Result<T> = crow_win32::Result<T>;

/// Straight (non-premultiplied) RGBA, components 0..=1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0.0);

    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }

    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

/// Rectangle in device-independent pixels.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }

    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    /// GPU via D3D. Loads the vendor's user-mode driver into the process.
    Hardware,
    /// CPU rasterization. No GPU driver in the process; costs CPU per frame.
    Software,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Leading,
    Center,
    Trailing,
}

/// Process-wide factories. Create one per UI thread and share it between surfaces.
pub struct Renderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    /// `None` when COM is not initialized on this thread; images are then unavailable.
    wic: Option<IWICImagingFactory>,
}

impl Renderer {
    pub fn new() -> Result<Self> {
        // SAFETY: plain factory creation with default options; the returned interfaces are
        // reference counted and released on drop.
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        // SAFETY: as above. The shared factory reuses the system font cache.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        // SAFETY: in-process class creation; fails cleanly (CO_E_NOTINITIALIZED) without COM.
        let wic: Option<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
        Ok(Self { d2d, dwrite, wic })
    }

    /// Copies an icon's pixels into a device-independent image (premultiplied BGRA).
    pub fn image_from_icon(&self, icon: &crow_win32::icon::Icon) -> Result<Image> {
        let wic = self.wic.as_ref().ok_or_else(|| {
            crow_win32::Error::new(E_NOINTERFACE, "WIC unavailable: no COM apartment")
        })?;
        // SAFETY: `wic` is live. CreateBitmapFromHICON copies the icon's pixels, so the
        // icon may be destroyed afterwards; a stale handle makes it fail. The converter and
        // bitmap are reference counted and released on drop.
        let bitmap = unsafe {
            let source = wic.CreateBitmapFromHICON(icon.raw())?;
            let converter = wic.CreateFormatConverter()?;
            converter.Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            wic.CreateBitmapFromSource(&converter, WICBitmapCacheOnLoad)?
        };
        Ok(Image {
            wic: bitmap,
            cache: RefCell::new(None),
        })
    }

    /// A single-line text style: no wrapping, trimmed with an ellipsis, vertically centered.
    /// The family falls back through DirectWrite's system font fallback for missing glyphs.
    pub fn text_style(
        &self,
        family: &str,
        size_dips: f32,
        weight: DWRITE_FONT_WEIGHT,
        align: Align,
    ) -> Result<TextStyle> {
        let family = crow_win32::wide(family);
        let locale = crow_win32::wide("");
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let format = unsafe {
            self.dwrite.CreateTextFormat(
                windows::core::PCWSTR(family.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dips,
                windows::core::PCWSTR(locale.as_ptr()),
            )?
        };
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        // SAFETY: `format` is a live text format; `trimming` outlives the call. A null
        // trimming sign means "trim without a sign" and is replaced below where possible.
        unsafe {
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetTextAlignment(match align {
                Align::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&format).ok();
            format.SetTrimming(&trimming, sign.as_ref())?;
        }
        Ok(TextStyle { format })
    }
}

pub struct TextStyle {
    format: IDWriteTextFormat,
}

/// A device-independent bitmap, such as a window icon. Not `Send` (COM objects of the UI
/// thread's apartment).
pub struct Image {
    wic: IWICBitmap,
    /// Direct2D copy for the render target with this id. Bitmaps belong to one target and
    /// die with it, so a new target (after device loss) rebuilds the copy on first draw.
    cache: RefCell<Option<(u64, ID2D1Bitmap)>>,
}

static NEXT_TARGET_ID: AtomicU64 = AtomicU64::new(1);

struct Target {
    id: u64,
    rt: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    size: (u32, u32),
    dpi: u32,
}

/// What happened to a frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frame {
    Presented,
    /// The device was lost; resources were dropped. Invalidate to draw again.
    DeviceLost,
    /// The window has no area (minimized); nothing was drawn.
    Empty,
}

/// Drawing state for one window.
pub struct Surface {
    win: Win,
    backend: Backend,
    target: Option<Target>,
    frames: u64,
}

impl Surface {
    pub fn new(win: Win, backend: Backend) -> Self {
        Self {
            win,
            backend,
            target: None,
            frames: 0,
        }
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    /// Frames presented since creation. A static UI must not increase this.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    fn ensure_target(&mut self, r: &Renderer) -> Result<&Target> {
        let size = self.win.client_size_px();
        let dpi = self.win.dpi();
        if self.target.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: match self.backend {
                    Backend::Hardware => D2D1_RENDER_TARGET_TYPE_HARDWARE,
                    Backend::Software => D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                },
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.win.hwnd().raw(),
                pixelSize: D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            // SAFETY: both property structs are initialized and outlive the call; the HWND
            // is our own live window.
            let rt = unsafe { r.d2d.CreateHwndRenderTarget(&props, &hwnd_props)? };
            // SAFETY: `rt` is live. Grayscale text antialiasing is required on targets with
            // an alpha channel; ClearType assumes an opaque background.
            let brush = unsafe {
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                rt.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?
            };
            self.target = Some(Target {
                id: NEXT_TARGET_ID.fetch_add(1, Ordering::Relaxed),
                rt,
                brush,
                size,
                dpi,
            });
        }
        let t = self.target.as_mut().expect("target was just created");
        if t.size != size {
            // SAFETY: live target; the size struct outlives the call.
            unsafe {
                t.rt.Resize(&D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                })?
            };
            t.size = size;
        }
        if t.dpi != dpi {
            // SAFETY: live target.
            unsafe { t.rt.SetDpi(dpi as f32, dpi as f32) };
            t.dpi = dpi;
        }
        Ok(t)
    }

    /// Draws one frame. Call only from `WM_PAINT`, inside [`Win::paint`].
    pub fn draw(&mut self, r: &Renderer, f: impl FnOnce(&mut Canvas<'_>)) -> Result<Frame> {
        let (w, h) = self.win.client_size_px();
        if w == 0 || h == 0 {
            return Ok(Frame::Empty);
        }
        let dpi = self.win.dpi();
        let t = self.ensure_target(r)?;
        let mut canvas = Canvas {
            t,
            size: (
                crow_win32::dpi::to_dips(w as i32, dpi),
                crow_win32::dpi::to_dips(h as i32, dpi),
            ),
        };
        // SAFETY: live target; BeginDraw/EndDraw are paired because `f` cannot unwind.
        unsafe { canvas.t.rt.BeginDraw() };
        f(&mut canvas);
        // SAFETY: as above.
        let end = unsafe { canvas.t.rt.EndDraw(None, None) };
        match end {
            Ok(()) => {
                self.frames += 1;
                Ok(Frame::Presented)
            }
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                self.target = None;
                Ok(Frame::DeviceLost)
            }
            Err(e) => Err(e),
        }
    }
}

/// Drawing operations for one frame. Coordinates are DIPs.
pub struct Canvas<'a> {
    t: &'a Target,
    size: (f32, f32),
}

impl Canvas<'_> {
    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    fn brush(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: live brush; the color struct outlives the call.
        unsafe { self.t.brush.SetColor(&c.d2d()) };
        &self.t.brush
    }

    pub fn clear(&mut self, c: Color) {
        // SAFETY: called between BeginDraw and EndDraw on a live target.
        unsafe { self.t.rt.Clear(Some(&c.d2d())) };
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let b = self.brush(c);
        // SAFETY: as above; `r` is converted to a temporary that outlives the call.
        unsafe { self.t.rt.FillRectangle(&r.d2d(), b) };
    }

    pub fn fill_round_rect(&mut self, r: Rect, radius: f32, c: Color) {
        let rr = D2D1_ROUNDED_RECT {
            rect: r.d2d(),
            radiusX: radius,
            radiusY: radius,
        };
        let b = self.brush(c);
        // SAFETY: as above.
        unsafe { self.t.rt.FillRoundedRectangle(&rr, b) };
    }

    /// Draws an image scaled into `r` with linear filtering. Images that cannot be uploaded
    /// to this target are skipped.
    pub fn image(&mut self, img: &Image, r: Rect, opacity: f32) {
        let mut cache = img.cache.borrow_mut();
        if cache.as_ref().map(|(id, _)| *id) != Some(self.t.id) {
            // SAFETY: live target and WIC bitmap; the bitmap properties default to the WIC
            // pixel format (premultiplied BGRA, converted in `image_from_icon`).
            match unsafe { self.t.rt.CreateBitmapFromWicBitmap(&img.wic, None) } {
                Ok(b) => *cache = Some((self.t.id, b)),
                Err(_) => return,
            }
        }
        let Some((_, bitmap)) = cache.as_ref() else {
            return;
        };
        // SAFETY: between BeginDraw and EndDraw on the target that owns `bitmap`; the
        // destination rect temporary outlives the call.
        unsafe {
            self.t.rt.DrawBitmap(
                bitmap,
                Some(&r.d2d()),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            )
        };
    }

    /// Draws UTF-16 text in `r`, clipped and trimmed to it.
    pub fn text(&mut self, text: &[u16], style: &TextStyle, r: Rect, c: Color) {
        let b = self.brush(c);
        // SAFETY: as above; `text` is a valid slice for the duration of the call.
        unsafe {
            self.t.rt.DrawText(
                text,
                &style.format,
                &r.d2d(),
                b,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }
}
