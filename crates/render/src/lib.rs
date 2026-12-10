//! Direct2D + DirectWrite drawing for CrowShell surfaces (spec §3).
//!
//! - Drawing happens only when something changed, so a static surface presents nothing.
//! - Device resources are created lazily and dropped on `D2DERR_RECREATE_TARGET` (GPU reset,
//!   driver update, remote-desktop switch); the next frame recreates them.
//! - Three targets share one [`Canvas`]: [`Surface`] (a normal window, hardware or software),
//!   [`LayeredSurface`] (a shaped, per-pixel translucent shell surface presented with
//!   `UpdateLayeredWindow`), and [`Renderer::snapshot`] (offscreen, saved as PNG, so the UI can
//!   be checked without a display).
//! - Images are device-independent WIC bitmaps; each target keeps the Direct2D copies of the
//!   images it drew, for as long as both exist (dropping a hidden panel's surface frees them),
//!   and makes them again after device loss. WIC needs a COM apartment on the thread
//!   (`crow_win32::com::init_sta`).
//!
//! This is still the spike-level API. The retained-mode UI layer (review R3) will sit above it.

mod image;
mod layered;
mod photo;
mod surface;

use core::cell::RefCell;
use core::mem::ManuallyDrop;
use core::sync::atomic::{AtomicU64, Ordering};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use windows::Win32::Foundation::E_NOINTERFACE;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory, ID2D1PathGeometry, ID2D1RenderTarget,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_TRIMMING_GRANULARITY_NONE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::Interface;
use windows_numerics::{Matrix3x2, Vector2};

pub use image::{Image, Pixels};
pub use layered::LayeredSurface;
pub use photo::{AnimationFrame, Orientation, Photo, fit_within};
pub use surface::Surface;
pub use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_BOLD as WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL as WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD as WEIGHT_SEMIBOLD,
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

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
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

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Whether they share any area.
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }

    pub fn offset(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h)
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

/// What happened to a frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frame {
    Presented,
    /// The device was lost and resources were dropped, or there is no frame to draw a part
    /// of. Draw again, all of it.
    DeviceLost,
    /// The surface has no area (minimized); nothing was drawn.
    Empty,
}

/// The factories. All renderers of a thread share one set, kept as long as any of them lives:
/// the software device behind each Direct2D factory costs several megabytes.
pub struct Renderer(Rc<Factories>);

struct Factories {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    /// `None` when COM is not initialized on this thread; images are then unavailable.
    wic: Option<IWICImagingFactory>,
}

thread_local! {
    static SHARED: RefCell<Weak<Factories>> = const { RefCell::new(Weak::new()) };
    /// What pop-ups are drawn with ([`LayeredSurface::popup`]). Not released when the thread
    /// ends: that may be when Direct2D is gone already.
    static POPUPS: ManuallyDrop<RefCell<Option<Rc<ID2D1Factory>>>> =
        const { ManuallyDrop::new(RefCell::new(None)) };
}

fn d2d_factory() -> Result<ID2D1Factory> {
    // SAFETY: plain factory creation with default options; the returned interface is reference
    // counted and released on drop.
    unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
}

/// The factory of this thread's pop-ups, made if there is none.
fn popup_factory() -> Result<Rc<ID2D1Factory>> {
    POPUPS.with(|p| {
        let mut p = p.borrow_mut();
        if let Some(f) = &*p {
            return Ok(f.clone());
        }
        let f = Rc::new(d2d_factory()?);
        *p = Some(f.clone());
        Ok(f)
    })
}

/// Frees what drawing pop-ups left behind (some 20 MB), if none is showing. To be called now
/// and then by a thread that shows them: the next one takes 10 ms longer to appear.
pub fn forget_popups() {
    POPUPS.with(|p| {
        let mut p = p.borrow_mut();
        if p.as_ref().is_some_and(|f| Rc::strong_count(f) == 1) {
            *p = None;
        }
    });
}

impl Factories {
    fn new() -> Result<Self> {
        let d2d = d2d_factory()?;
        // SAFETY: plain factory creation, as above. The shared factory reuses the system font cache.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        // SAFETY: in-process class creation; fails cleanly (CO_E_NOTINITIALIZED) without COM.
        let wic: Option<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
        Ok(Self { d2d, dwrite, wic })
    }
}

impl Renderer {
    pub fn new() -> Result<Self> {
        let shared = SHARED.with(|s| s.borrow().upgrade());
        // Made before COM was there: look for WIC again.
        if let Some(f) = shared.filter(|f| f.wic.is_some()) {
            return Ok(Self(f));
        }
        let f = Rc::new(Factories::new()?);
        SHARED.with(|s| *s.borrow_mut() = Rc::downgrade(&f));
        Ok(Self(f))
    }

    fn wic(&self) -> Result<&IWICImagingFactory> {
        self.0.wic.as_ref().ok_or_else(|| {
            crow_win32::Error::new(E_NOINTERFACE, "WIC unavailable: no COM apartment")
        })
    }

    /// A single-line text style: no wrapping, trimmed with an ellipsis, vertically centered.
    /// Missing families and glyphs fall back through DirectWrite's system font fallback.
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
            self.0.dwrite.CreateTextFormat(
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
        // SAFETY: `format` is a live text format; `trimming` outlives the call.
        unsafe {
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetTextAlignment(match align {
                Align::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let sign = self.0.dwrite.CreateEllipsisTrimmingSign(&format).ok();
            format.SetTrimming(&trimming, sign.as_ref())?;
        }
        Ok(TextStyle { format })
    }

    /// The installed font families (name in the user's language) and how many styles each has.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nn-dwrite-idwritefontcollection>
    pub fn font_families(&self) -> Result<Vec<(String, u32)>> {
        let mut v = Vec::new();
        // SAFETY: live factory; every out-pointer outlives its call; name buffers hold the
        // length asked for plus the terminator.
        unsafe {
            let mut fonts = None;
            self.0.dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let fonts = fonts.ok_or_else(crow_win32::Error::empty)?;
            for i in 0..fonts.GetFontFamilyCount() {
                let family = fonts.GetFontFamily(i)?;
                let names = family.GetFamilyNames()?;
                let (mut at, mut found) = (0u32, windows::core::BOOL(0));
                let en = crow_win32::wide("en-us");
                let _ =
                    names.FindLocaleName(windows::core::PCWSTR(en.as_ptr()), &mut at, &mut found);
                if !found.as_bool() {
                    at = 0;
                }
                let mut buf = vec![0u16; names.GetStringLength(at)? as usize + 1];
                names.GetString(at, &mut buf)?;
                buf.pop();
                v.push((String::from_utf16_lossy(&buf), family.GetFontCount()));
            }
        }
        Ok(v)
    }

    /// Height of `text` laid out in `style` within `width` DIPs (wrapping if the style wraps).
    pub fn measure_height(&self, text: &[u16], style: &TextStyle, width: f32) -> f32 {
        // SAFETY: `text` and the format are valid for the call; the layout is released on drop.
        let layout = unsafe {
            self.0
                .dwrite
                .CreateTextLayout(text, &style.format, width.max(1.0), 100_000.0)
        };
        let Ok(layout) = layout else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `m` outlives the call.
        match unsafe { layout.GetMetrics(&mut m) } {
            Ok(()) => m.height,
            Err(_) => 0.0,
        }
    }

    /// Width of `text` laid out on one line in `style`, in DIPs.
    pub fn measure(&self, text: &[u16], style: &TextStyle) -> f32 {
        // SAFETY: `text` and the format are valid for the call; the layout is released on drop.
        let layout = unsafe {
            self.0
                .dwrite
                .CreateTextLayout(text, &style.format, 100_000.0, 1_000.0)
        };
        let Ok(layout) = layout else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `m` outlives the call.
        match unsafe { layout.GetMetrics(&mut m) } {
            Ok(()) => m.widthIncludingTrailingWhitespace,
            Err(_) => 0.0,
        }
    }
}

pub struct TextStyle {
    format: IDWriteTextFormat,
}

impl TextStyle {
    /// The same style without cutting text short with an ellipsis where it does not fit
    /// (terminals: a symbol wider than its cell still shows).
    pub fn untrimmed(self) -> Result<Self> {
        let none = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_NONE,
            delimiter: 0,
            delimiterCount: 0,
        };
        // SAFETY: a live text format owned by this style; `none` outlives the call.
        unsafe { self.format.SetTrimming(&none, None)? };
        Ok(self)
    }

    /// The same style wrapping onto several lines, top-aligned in its rectangle (body text).
    /// Text that still does not fit is cut at the rectangle.
    pub fn wrapped(self) -> Result<Self> {
        // SAFETY: `format` is a live text format owned by this style.
        unsafe {
            self.format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            self.format
                .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
        }
        Ok(self)
    }
}

/// Unique id per image, for the targets' copies of it.
fn next_image_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The Direct2D device behind a target: the factory's, shared by all its targets.
fn device_of(rt: &ID2D1RenderTarget) -> Option<ID2D1Device> {
    let dc = rt.cast::<ID2D1DeviceContext>().ok()?;
    // SAFETY: a live device context; its device is a counted reference.
    unsafe { dc.GetDevice() }.ok()
}

/// Frees what the device keeps from drawing (glyphs, gradients, vertices) to use again.
/// <https://learn.microsoft.com/en-us/windows/win32/api/d2d1_1/nf-d2d1_1-id2d1device-clearresources>
fn clear(device: Option<ID2D1Device>) {
    if let Some(d) = device {
        // SAFETY: a live device, on the thread that draws with it.
        unsafe { d.ClearResources(0) };
    }
}

fn premultiplied_bgra() -> D2D1_PIXEL_FORMAT {
    D2D1_PIXEL_FORMAT {
        format: DXGI_FORMAT_B8G8R8A8_UNORM,
        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
    }
}

/// A render target's Direct2D copies of the images it drew, by image id, each with whether its
/// image still exists.
#[derive(Default)]
struct Bitmaps(RefCell<HashMap<u64, (Weak<()>, ID2D1Bitmap)>>);

impl Bitmaps {
    /// Frees the copies of images that are gone. Called before each frame.
    fn forget_dropped(&self) {
        self.0
            .borrow_mut()
            .retain(|_, (image, _)| image.strong_count() > 0);
    }
}

/// Drawing operations for one frame. Coordinates are DIPs.
pub struct Canvas<'a> {
    rt: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    bitmaps: &'a Bitmaps,
    size: (f32, f32),
    /// Where the canvas's corner is on the target: not at its corner when only a part of a
    /// surface is drawn.
    base: (f32, f32),
}

impl<'a> Canvas<'a> {
    fn new(
        rt: &'a ID2D1RenderTarget,
        brush: &'a ID2D1SolidColorBrush,
        bitmaps: &'a Bitmaps,
        size: (f32, f32),
    ) -> Self {
        bitmaps.forget_dropped();
        Self {
            rt,
            brush,
            bitmaps,
            size,
            base: (0.0, 0.0),
        }
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    fn brush(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: live brush; the color struct outlives the call.
        unsafe { self.brush.SetColor(&c.d2d()) };
        self.brush
    }

    /// Moves the origin for the drawing calls that follow (absolute, not cumulative).
    pub fn set_origin(&mut self, x: f32, y: f32) {
        // SAFETY: called between BeginDraw and EndDraw on a live target.
        unsafe {
            self.rt
                .SetTransform(&Matrix3x2::translation(self.base.0 + x, self.base.1 + y))
        };
    }

    /// Runs `f` with drawing clipped to `r`.
    pub fn clip(&mut self, r: Rect, f: impl FnOnce(&mut Self)) {
        // SAFETY: between BeginDraw and EndDraw; push and pop are paired because `f` cannot
        // unwind (panic = "abort").
        unsafe {
            self.rt
                .PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE)
        };
        f(self);
        // SAFETY: pops the clip pushed above.
        unsafe { self.rt.PopAxisAlignedClip() };
    }

    pub fn clear(&mut self, c: Color) {
        // SAFETY: called between BeginDraw and EndDraw on a live target.
        unsafe { self.rt.Clear(Some(&c.d2d())) };
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let b = self.brush(c);
        // SAFETY: as above; `r` is converted to a temporary that outlives the call.
        unsafe { self.rt.FillRectangle(&r.d2d(), b) };
    }

    pub fn fill_round_rect(&mut self, r: Rect, radius: f32, c: Color) {
        let b = self.brush(c);
        // SAFETY: as above.
        unsafe { self.rt.FillRoundedRectangle(&rounded(r, radius), b) };
    }

    /// Strokes a rounded rectangle. For a crisp hairline, pass `r` inset by half the width.
    pub fn stroke_round_rect(&mut self, r: Rect, radius: f32, c: Color, width: f32) {
        let b = self.brush(c);
        // SAFETY: as above; no stroke style (solid).
        unsafe {
            self.rt
                .DrawRoundedRectangle(&rounded(r, radius), b, width, None)
        };
    }

    pub fn fill_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: Color) {
        let e = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: rx,
            radiusY: ry,
        };
        let b = self.brush(c);
        // SAFETY: as above.
        unsafe { self.rt.FillEllipse(&e, b) };
    }

    pub fn stroke_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: Color, width: f32) {
        let e = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: rx,
            radiusY: ry,
        };
        let b = self.brush(c);
        // SAFETY: between BeginDraw and EndDraw on a live target; solid stroke.
        unsafe { self.rt.DrawEllipse(&e, b, width, None) };
    }

    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), c: Color, width: f32) {
        let b = self.brush(c);
        // SAFETY: as above.
        unsafe {
            self.rt.DrawLine(
                Vector2 {
                    x: from.0,
                    y: from.1,
                },
                Vector2 { x: to.0, y: to.1 },
                b,
                width,
                None,
            )
        };
    }

    /// Fills the polygon through `points`, closed back to the first (graphs' areas).
    /// Microsoft Learn: `ID2D1Factory::CreatePathGeometry`, `ID2D1GeometrySink`,
    /// `ID2D1RenderTarget::FillGeometry`.
    pub fn fill_polygon(&mut self, points: &[(f32, f32)], c: Color) {
        if let Some(g) = self.path(points, true) {
            let b = self.brush(c);
            // SAFETY: between BeginDraw and EndDraw on a live target; live geometry and brush;
            // no opacity brush.
            unsafe { self.rt.FillGeometry(&g, b, None) };
        }
    }

    /// Strokes the open line through `points`, solid (graphs' lines).
    pub fn polyline(&mut self, points: &[(f32, f32)], c: Color, width: f32) {
        if let Some(g) = self.path(points, false) {
            let b = self.brush(c);
            // SAFETY: as above; no stroke style (solid).
            unsafe { self.rt.DrawGeometry(&g, b, width, None) };
        }
    }

    /// A path geometry through `points` (at least two), closed and filled or open.
    fn path(&self, points: &[(f32, f32)], closed: bool) -> Option<ID2D1PathGeometry> {
        let (first, rest) = points.split_first()?;
        if rest.is_empty() {
            return None;
        }
        let v: Vec<Vector2> = rest.iter().map(|p| Vector2 { x: p.0, y: p.1 }).collect();
        // SAFETY: the render target is live; the factory, geometry and sink are owned COM
        // references released on drop; `v` outlives AddLines; the sink is closed before the
        // geometry is returned (documented order: Open, figures, Close).
        unsafe {
            let f: ID2D1Factory = self.rt.GetFactory().ok()?;
            let g = f.CreatePathGeometry().ok()?;
            let sink = g.Open().ok()?;
            sink.BeginFigure(
                Vector2 {
                    x: first.0,
                    y: first.1,
                },
                if closed {
                    D2D1_FIGURE_BEGIN_FILLED
                } else {
                    D2D1_FIGURE_BEGIN_HOLLOW
                },
            );
            sink.AddLines(&v);
            sink.EndFigure(if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
            sink.Close().ok()?;
            Some(g)
        }
    }

    /// Fills a rounded rectangle with a vertical gradient from `top` to `bottom`.
    pub fn fill_round_rect_vgradient(&mut self, r: Rect, radius: f32, top: Color, bottom: Color) {
        self.fill_round_rects_linear(&[r], radius, (r.x, r.y), (r.x, r.bottom()), top, bottom);
    }

    /// Fills several rounded rectangles with one linear gradient running from `from` (color
    /// `c0`) to `to` (color `c1`), so the gradient continues across the shapes.
    pub fn fill_round_rects_linear(
        &mut self,
        rects: &[Rect],
        radius: f32,
        from: (f32, f32),
        to: (f32, f32),
        c0: Color,
        c1: Color,
    ) {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: c0.d2d(),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: c1.d2d(),
            },
        ];
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 {
                x: from.0,
                y: from.1,
            },
            endPoint: Vector2 { x: to.0, y: to.1 },
        };
        // SAFETY: live target; the stop array and property struct outlive the calls. The brush
        // is created per call: frames are rare, and gradients are few.
        unsafe {
            let Ok(coll) = self.rt.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let Ok(brush) = self.rt.CreateLinearGradientBrush(&props, None, &coll) else {
                return;
            };
            for r in rects {
                self.rt.FillRoundedRectangle(&rounded(*r, radius), &brush);
            }
        }
    }

    /// A soft drop shadow for a rounded rectangle, approximated by stacked translucent layers
    /// (no effects pipeline needed). `blur` is the spread in DIPs; `c.a` the peak opacity.
    pub fn shadow(&mut self, r: Rect, radius: f32, dy: f32, blur: f32, c: Color) {
        let steps = (blur / 1.5).ceil().clamp(4.0, 24.0) as usize;
        let a = 1.0 - (1.0 - c.a.clamp(0.0, 0.99)).powf(1.0 / steps as f32);
        for i in 0..steps {
            let t = (i as f32 + 0.5) / steps as f32; // 0 = outermost layer
            let spread = blur * (0.5 - t);
            let layer = Rect::new(
                r.x - spread,
                r.y + dy - spread,
                r.w + 2.0 * spread,
                r.h + 2.0 * spread,
            );
            self.fill_round_rect(layer, (radius + spread).max(0.0), c.with_alpha(a));
        }
    }

    fn bitmap(&self, img: &Image) -> Option<ID2D1Bitmap> {
        let mut bitmaps = self.bitmaps.0.borrow_mut();
        if let Some((_, b)) = bitmaps.get(&img.id) {
            return Some(b.clone());
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: premultiplied_bgra(),
            dpiX: img.dpi,
            dpiY: img.dpi,
        };
        // SAFETY: live target and WIC bitmap (premultiplied BGRA); `props` outlives the call.
        let b = unsafe { self.rt.CreateBitmapFromWicBitmap(&img.wic, Some(&props)) }.ok()?;
        bitmaps.insert(img.id, (img.alive(), b.clone()));
        Some(b)
    }

    /// Draws an image scaled into `r` with linear filtering. Images that cannot be uploaded
    /// to this target are skipped.
    pub fn image(&mut self, img: &Image, r: Rect, opacity: f32) {
        let Some(bitmap) = self.bitmap(img) else {
            return;
        };
        // SAFETY: between BeginDraw and EndDraw on the target that owns `bitmap`; the
        // destination rect temporary outlives the call.
        unsafe {
            self.rt.DrawBitmap(
                &bitmap,
                Some(&r.d2d()),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            )
        };
    }

    /// Draws a photo scaled into `r`: filtered well when made smaller, and with its pixels
    /// shown as squares when `pixelated` (looking closely). `image` is cheaper, for icons.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/d2d1_1/ne-d2d1_1-d2d1_interpolation_mode>
    pub fn photo(&mut self, img: &Image, r: Rect, opacity: f32, pixelated: bool) {
        let Ok(dc) = self.rt.cast::<ID2D1DeviceContext>() else {
            return self.image(img, r, opacity);
        };
        let Some(bitmap) = self.bitmap(img) else {
            return;
        };
        let (w, _) = img.size();
        let mut dpi = 96.0;
        let mut dpi_y = 96.0;
        // SAFETY: live target; out-pointers outlive the call.
        unsafe { self.rt.GetDpi(&mut dpi, &mut dpi_y) };
        let mode = if pixelated {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else if r.w * dpi / 96.0 < w as f32 - 0.5 {
            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
        } else {
            D2D1_INTERPOLATION_MODE_LINEAR
        };
        // SAFETY: between BeginDraw and EndDraw on the target that owns `bitmap` (the device
        // context is the same object); the destination rect outlives the call.
        unsafe { dc.DrawBitmap(&bitmap, Some(&r.d2d()), opacity, mode, None, None) };
    }

    /// Fills a rounded rectangle with an image placed at the current origin at its own DPI
    /// (a backdrop the size of the surface), so only the shape shows.
    pub fn fill_round_rect_image(&mut self, img: &Image, r: Rect, radius: f32) {
        let Some(bitmap) = self.bitmap(img) else {
            return;
        };
        let props = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        // SAFETY: live target and bitmap; property structs outlive the calls.
        unsafe {
            let Ok(brush) = self.rt.CreateBitmapBrush(&bitmap, Some(&props), None) else {
                return;
            };
            self.rt.FillRoundedRectangle(&rounded(r, radius), &brush);
        }
    }

    /// Fills a rounded rectangle with `img` scaled to cover it (centered, cropped, aspect kept):
    /// photos and wallpapers in cards. (`fill_round_rect_image` keeps the image at the canvas
    /// origin, for backdrops that cover the whole surface.)
    pub fn fill_round_rect_image_cover(&mut self, img: &Image, r: Rect, radius: f32) {
        let Some(bitmap) = self.bitmap(img) else {
            return;
        };
        let props = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        // SAFETY: live target and bitmap; property structs outlive the calls.
        unsafe {
            let size = bitmap.GetSize();
            if size.width <= 0.0 || size.height <= 0.0 {
                return;
            }
            let Ok(brush) = self.rt.CreateBitmapBrush(&bitmap, Some(&props), None) else {
                return;
            };
            let s = (r.w / size.width).max(r.h / size.height);
            let (dx, dy) = (
                r.x + (r.w - size.width * s) / 2.0,
                r.y + (r.h - size.height * s) / 2.0,
            );
            brush.SetTransform(&(Matrix3x2::scale(s, s) * Matrix3x2::translation(dx, dy)));
            self.rt.FillRoundedRectangle(&rounded(r, radius), &brush);
        }
    }

    /// Draws UTF-16 text in `r`, clipped and trimmed to it.
    pub fn text(&mut self, text: &[u16], style: &TextStyle, r: Rect, c: Color) {
        let b = self.brush(c);
        // SAFETY: as above; `text` is a valid slice for the duration of the call.
        unsafe {
            self.rt.DrawText(
                text,
                &style.format,
                &r.d2d(),
                b,
                // Color glyphs (emoji) where the font has them, from Windows 8.1 on.
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }
}

fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    let radius = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    D2D1_ROUNDED_RECT {
        rect: r.d2d(),
        radiusX: radius,
        radiusY: radius,
    }
}
