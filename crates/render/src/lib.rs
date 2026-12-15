//! Direct2D + DirectWrite drawing for CrowShell surfaces (spec §3).
//!
//! - Drawing happens only when something changed, so a static surface presents nothing.
//! - Device resources are created lazily and dropped on `D2DERR_RECREATE_TARGET` (GPU reset,
//!   driver update, remote-desktop switch); the next frame recreates them.
//! - Three targets share one [`Canvas`]: [`Surface`] (a normal window, hardware or software),
//!   [`LayeredSurface`] (a shaped, per-pixel translucent shell surface presented with
//!   `UpdateLayeredWindow`), and [`Renderer::snapshot`] (offscreen, saved as PNG, so the UI can
//!   be checked without a display).
//! - Images are device-independent WIC bitmaps; each [`Image`] caches the Direct2D bitmap for
//!   the target that last drew it and rebuilds it after device loss. WIC needs a COM apartment
//!   on the thread (`crow_win32::com::init_sta`).
//!
//! This is still the spike-level API. The retained-mode UI layer (review R3) will sit above it.

#[macro_use]
extern crate crow_win32;

pub mod accent;
mod composed;
mod copies;
mod display;
mod edited;
mod ellipsis;
mod fontfile;
mod fonts;
pub mod ffmpeg;
mod frames;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
mod gauge;
pub mod glass;
mod image;
pub mod jpeg;
pub mod kept;
mod layered;
mod layout;
mod looks;
mod mono;
mod outline;
mod photo;
mod print;
mod raster;
mod rich;
pub mod stage;
mod surface;
mod target;
mod text;
pub mod video;

use core::cell::Cell;
use core::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::E_NOINTERFACE;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_EXTEND_MODE_WRAP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_PRIMITIVE_BLEND_COPY, D2D1_PRIMITIVE_BLEND_SOURCE_OVER, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DeviceContext, ID2D1Factory, ID2D1PathGeometry,
    ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_TRIMMING_GRANULARITY_NONE, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::Interface;
use windows_numerics::{Matrix3x2, Vector2};

pub use composed::Composed;
pub use display::{Face, Line, Paint, Paragraph};
pub use edited::can_write;
pub use fontfile::{FontFace, FontFile};
pub use frames::Gif;
pub use gauge::Arc;
pub use image::{Image, Pixels};
pub use layered::{LayeredParts, LayeredSurface, first_drawn};
pub use layout::TextLayout;
pub use looks::Looks;
pub use mono::MonoFont;
pub use outline::Shape;
pub use photo::{AnimationFrame, Orientation, Photo, fit_within};
pub use raster::{Pen, Raster, TextLook, on_white};
pub use rich::{RichAlign, RichText, Room, Run};
pub use surface::Surface;
pub use target::rest;
pub use text::TextBlock;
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

    /// The user's accent color, whatever it is when something is drawn ([`accent`]). Its
    /// red, green and blue are not the color's until [`Color::resolved`].
    pub const fn accent(a: f32) -> Self {
        Self {
            r: accent::MARK,
            g: 0.0,
            b: 0.0,
            a,
        }
    }

    /// The color itself, also if it is the accent color.
    pub fn resolved(self) -> Self {
        if self.r != accent::MARK {
            return self;
        }
        let (r, g, b) = accent::get();
        Self::rgba(r, g, b, self.a)
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// This color drawn on top of `below`.
    pub fn over(self, below: Color) -> Color {
        let (this, below) = (self.resolved(), below.resolved());
        let a = self.a + below.a * (1.0 - self.a);
        if a <= 0.0 {
            return Color::TRANSPARENT;
        }
        let mix = |x: f32, y: f32| (x * self.a + y * below.a * (1.0 - self.a)) / a;
        Color {
            r: mix(this.r, below.r),
            g: mix(this.g, below.g),
            b: mix(this.b, below.b),
            a,
        }
    }

    fn d2d(self) -> D2D1_COLOR_F {
        let c = self.resolved();
        D2D1_COLOR_F {
            r: c.r,
            g: c.g,
            b: c.b,
            a: c.a,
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
/// For measuring how long starting takes (`crow_win32::trace`).
pub(crate) static FIRST_FRAME: crow_win32::trace::Once = crow_win32::trace::Once::new();

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frame {
    Presented,
    /// The device was lost and resources were dropped, or there is no frame to draw a part
    /// of. Draw again, all of it.
    DeviceLost,
    /// The surface has no area (minimized); nothing was drawn.
    Empty,
}

/// Process-wide factories. Create one per UI thread and share it between surfaces (clones use
/// the same factories).
#[derive(Clone)]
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

    fn wic(&self) -> Result<&IWICImagingFactory> {
        self.wic.as_ref().ok_or_else(|| {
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
        let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
        self.text_style_of(family, size_dips, (None, weight, style, stretch), align)
    }

    /// The same in a font of a collection's.
    fn text_style_of(
        &self,
        family: &str,
        size_dips: f32,
        (fonts, weight, style, stretch): (
            Option<&IDWriteFontCollection>,
            DWRITE_FONT_WEIGHT,
            DWRITE_FONT_STYLE,
            DWRITE_FONT_STRETCH,
        ),
        align: Align,
    ) -> Result<TextStyle> {
        let font = Font {
            family: crow_win32::wide(family),
            size: size_dips,
            weight,
            style,
            stretch,
            fonts: fonts.cloned(),
            align,
        };
        let format = font.format(&self.dwrite)?;
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let sign = ellipsis::Ellipsis::sign(&self.dwrite, font);
        // SAFETY: `format` is a live text format; `trimming` outlives the call.
        unsafe { format.SetTrimming(&trimming, &sign)? };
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
            self.dwrite.GetSystemFontCollection(&mut fonts, true)?;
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
            self.dwrite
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
            self.dwrite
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

/// What a [`TextStyle`] is made from.
struct Font {
    /// NUL-terminated.
    family: Vec<u16>,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    style: DWRITE_FONT_STYLE,
    stretch: DWRITE_FONT_STRETCH,
    /// Where it is, if not among the system's.
    fonts: Option<IDWriteFontCollection>,
    align: Align,
}

impl Font {
    /// For a single line, centered from top to bottom, not trimmed.
    fn format(&self, dwrite: &IDWriteFactory) -> Result<IDWriteTextFormat> {
        let locale = crow_win32::wide("");
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let format = unsafe {
            dwrite.CreateTextFormat(
                windows::core::PCWSTR(self.family.as_ptr()),
                self.fonts.as_ref(),
                self.weight,
                self.style,
                self.stretch,
                self.size,
                windows::core::PCWSTR(locale.as_ptr()),
            )?
        };
        // SAFETY: `format` is a live text format.
        unsafe {
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetTextAlignment(match self.align {
                Align::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
        }
        Ok(format)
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

/// Unique id per render target, so images can tell whether their cached bitmap belongs to the
/// target drawing them now.
fn next_target_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn premultiplied_bgra() -> D2D1_PIXEL_FORMAT {
    D2D1_PIXEL_FORMAT {
        format: DXGI_FORMAT_B8G8R8A8_UNORM,
        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
    }
}

/// Drawing operations for one frame. Coordinates are DIPs.
pub struct Canvas<'a> {
    rt: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    target_id: u64,
    size: (f32, f32),
    /// Where drawing waits to be done, and about how much of it does.
    queue: Option<&'a ID3D11DeviceContext>,
    queued: Cell<usize>,
    /// The color the frame was cleared to, and whether that is still all there is.
    base: Option<Color>,
    bare: bool,
    origin: (f32, f32),
    /// How the surface is see-through; `None` when it is not ([`Canvas::panel`]).
    glass: Option<glass::Glass>,
    /// The panels drawn in this frame, for the glass behind them.
    panels: Vec<(Rect, f32)>,
}

/// The most that waits, in shapes (8 each) and characters. Every shape that waits is up to
/// 80 KB; done so often, a frame is drawn no slower.
const MAX_QUEUED: usize = 400;

impl<'a> Canvas<'a> {
    fn new(
        rt: &'a ID2D1RenderTarget,
        brush: &'a ID2D1SolidColorBrush,
        target_id: u64,
        size: (f32, f32),
    ) -> Self {
        Self {
            rt,
            brush,
            target_id,
            size,
            queue: None,
            queued: Cell::new(0),
            base: None,
            bare: false,
            origin: (0.0, 0.0),
            glass: None,
            panels: Vec::new(),
        }
    }

    /// Has what is drawn done a piece at a time. WARP otherwise collects a whole frame's work
    /// (over a kilobyte for every character: several megabytes for a window full of text), and
    /// keeps the memory.
    fn in_pieces(mut self, context: &'a ID3D11DeviceContext) -> Self {
        self.queue = Some(context);
        self
    }

    /// `work` more shapes or characters are about to be drawn.
    fn queue(&mut self, work: usize) {
        self.bare = false;
        let waiting = self.queued.get() + work;
        self.queued.set(waiting);
        if let Some(q) = self.queue
            && waiting > MAX_QUEUED
        {
            self.queued.set(work);
            // SAFETY: between BeginDraw and EndDraw on a live target of this device. A failure
            // is reported again by EndDraw.
            unsafe {
                let _ = self.rt.Flush(None, None);
                q.Flush();
            }
        }
    }

    /// How this surface is see-through (Aero-glass), if it is.
    pub fn glass(&self) -> Option<glass::Glass> {
        self.glass
    }

    /// The background of a shell surface: filled with `solid`, or a pane of Aero-glass when
    /// that is on (and the surface is one that lets what is behind it through).
    pub fn panel(&mut self, r: Rect, radius: f32, solid: Color) {
        let Some(g) = self.glass else {
            return self.fill_round_rect(r, radius, solid);
        };
        let (ox, oy) = self.origin;
        self.panels.push((r.offset(ox, oy), radius));
        // The tint *replaces* what is there: the panel's shadow must not darken the glass.
        match self.rt.cast::<ID2D1DeviceContext>() {
            // SAFETY: between BeginDraw and EndDraw on the same target; set back right after.
            Ok(dc) => unsafe {
                dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                self.fill_round_rect(r, radius, g.color());
                dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            },
            Err(_) => self.fill_round_rect(r, radius, g.color()),
        }
        if g.effect == glass::Effect::Frosted {
            self.grain(r, radius, f32::from(g.grain) / 50.0);
        }
        if g.shine > 0 {
            self.gloss(r, radius, g);
            let edge = g.light(0.16);
            self.stroke_round_rect(r.inset(1.5, 1.5), (radius - 1.5).max(0.0), edge, 1.0);
        }
    }

    /// The light on the upper part of a pane of glass, as on Windows 7's.
    fn gloss(&mut self, r: Rect, radius: f32, g: glass::Glass) {
        let h = (r.h * 0.48).min(26.0);
        self.clip(Rect::new(r.x, r.y, r.w, h), |c| {
            c.fill_round_rects_linear(
                &[r],
                radius,
                (r.x, r.y),
                (r.x, r.y + h),
                g.light(0.17),
                g.light(0.05),
            );
        });
    }

    /// Frosted glass' fine grain.
    fn grain(&mut self, r: Rect, radius: f32, strength: f32) {
        const N: u32 = 64;
        static NOISE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let noise = NOISE.get_or_init(|| {
            let mut x = 0x2545_F491u32;
            (0..N * N)
                .flat_map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    let a = (x >> 24) as u8 / 7; // premultiplied white, up to 14 %
                    [a; 4]
                })
                .collect()
        });
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: premultiplied_bgra(),
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let wrap = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_WRAP,
            extendModeY: D2D1_EXTEND_MODE_WRAP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        let size = D2D_SIZE_U {
            width: N,
            height: N,
        };
        // SAFETY: live target; `noise` holds N rows of N 4-byte pixels and, like the property
        // structs, outlives the calls.
        unsafe {
            let data = Some(noise.as_ptr() as *const core::ffi::c_void);
            let Ok(bitmap) = self.rt.CreateBitmap(size, data, N * 4, &props) else {
                return;
            };
            let Ok(brush) = self.rt.CreateBitmapBrush(&bitmap, Some(&wrap), None) else {
                return;
            };
            brush.SetOpacity(0.5 * strength);
            self.rt.FillRoundedRectangle(&rounded(r, radius), &brush);
        }
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    fn brush(&mut self, c: Color) -> &'a ID2D1SolidColorBrush {
        self.queue(8);
        // SAFETY: live brush; the color struct outlives the call.
        unsafe { self.brush.SetColor(&c.d2d()) };
        self.brush
    }

    /// Moves the origin for the drawing calls that follow (absolute, not cumulative).
    pub fn set_origin(&mut self, x: f32, y: f32) {
        self.origin = (x, y);
        // SAFETY: called between BeginDraw and EndDraw on a live target.
        unsafe { self.rt.SetTransform(&Matrix3x2::translation(x, y)) };
    }

    /// Runs `f` with everything it draws scaled about a point: `scale` times as large as
    /// otherwise, across and down. [`Canvas::set_origin`] must not be called in it, and
    /// panels in it are drawn solid.
    pub fn scaled(&mut self, about: (f32, f32), scale: (f32, f32), f: impl FnOnce(&mut Self)) {
        let mut before = Matrix3x2::identity();
        let m = Matrix3x2 {
            m11: scale.0,
            m12: 0.0,
            m21: 0.0,
            m22: scale.1,
            m31: about.0 * (1.0 - scale.0),
            m32: about.1 * (1.0 - scale.1),
        };
        // SAFETY: between BeginDraw and EndDraw on a live target; `before` outlives the call.
        unsafe {
            self.rt.GetTransform(&mut before);
            self.rt.SetTransform(&(m * before));
        }
        let glass = self.glass.take();
        f(self);
        self.glass = glass;
        // SAFETY: as above.
        unsafe { self.rt.SetTransform(&before) };
    }

    /// Runs `f` with everything it draws moved. As in [`Canvas::scaled`], with no
    /// [`Canvas::set_origin`].
    pub fn moved(&mut self, x: f32, y: f32, f: impl FnOnce(&mut Self)) {
        let mut before = Matrix3x2::identity();
        // SAFETY: between BeginDraw and EndDraw on a live target; `before` outlives the call.
        unsafe {
            self.rt.GetTransform(&mut before);
            self.rt
                .SetTransform(&(Matrix3x2::translation(x, y) * before));
        }
        f(self);
        // SAFETY: as above.
        unsafe { self.rt.SetTransform(&before) };
    }

    /// Runs `f` with drawing clipped to `r`.
    pub fn clip(&mut self, r: Rect, f: impl FnOnce(&mut Self)) {
        self.bare = false;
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

    /// Gives every pixel (inside the clip) this color.
    pub fn clear(&mut self, c: Color) {
        (self.base, self.bare) = (Some(c), true);
        // SAFETY: called between BeginDraw and EndDraw on a live target.
        unsafe { self.rt.Clear(Some(&c.d2d())) };
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        // The window's background: blending it with every pixel is dear, and all of them are
        // the same.
        let all = r.x <= 0.0 && r.y <= 0.0 && r.right() >= self.size.0 && r.bottom() >= self.size.1;
        if let (true, true, Some(base)) = (all, self.bare && self.origin == (0.0, 0.0), self.base) {
            return self.clear(c.over(base));
        }
        let b = self.brush(c);
        // SAFETY: as above; `r` is converted to a temporary that outlives the call.
        unsafe { self.rt.FillRectangle(&r.d2d(), b) };
    }

    /// [`Canvas::fill_round_rect`] for a large area in which nothing was drawn since the frame
    /// was cleared: nearly all of it can be given its color without blending, for a fraction
    /// of the work in software.
    pub fn fill_round_rect_on_base(&mut self, r: Rect, radius: f32, c: Color) {
        let (base, (x, y)) = match (self.base, self.whole_pixels(r, radius)) {
            (Some(base), Some(middle)) => (base, middle),
            _ => return self.fill_round_rect(r, radius, c),
        };
        let edges = [
            (r.x - 1.0, r.y - 1.0, r.right() + 1.0, y.0),
            (r.x - 1.0, y.1, r.right() + 1.0, r.bottom() + 1.0),
            (r.x - 1.0, y.0, x.0, y.1),
            (x.1, y.0, r.right() + 1.0, y.1),
        ];
        for (x0, y0, x1, y1) in edges {
            self.clip(Rect::new(x0, y0, x1 - x0, y1 - y0), |t| {
                t.fill_round_rect(r, radius, c)
            });
        }
        let middle = Rect::new(x.0, y.0, x.1 - x.0, y.1 - y.0);
        let flat = c.over(base);
        // SAFETY: between BeginDraw and EndDraw on a live target; Clear keeps to the clip.
        self.clip(middle, |t| unsafe { t.rt.Clear(Some(&flat.d2d())) });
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
        self.queue(32);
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

    /// The [`Canvas::shadow`] of something that is drawn over it next, and hides it: a rounded
    /// rectangle without any see-through in it (but for its corners). Only what is left of the
    /// shadow then is drawn, which for a large panel is a fraction of the work.
    pub fn shadow_around(&mut self, r: Rect, radius: f32, dy: f32, blur: f32, c: Color) {
        let Some((x, y)) = self.whole_pixels(r, radius) else {
            return self.shadow(r, radius, dy, blur, c);
        };
        // As far as the shadow reaches.
        let out = Rect::new(
            r.x - blur,
            r.y - blur - dy.abs(),
            r.w + 2.0 * blur,
            r.h + 2.0 * (blur + dy.abs()),
        );
        let parts = [
            (out.x, out.y, out.right(), y.0),
            (out.x, y.1, out.right(), out.bottom()),
            (out.x, y.0, x.0, y.1),
            (x.1, y.0, out.right(), y.1),
        ];
        for (x0, y0, x1, y1) in parts {
            self.clip(Rect::new(x0, y0, x1 - x0, y1 - y0), |t| {
                t.shadow(r, radius, dy, blur, c)
            });
        }
    }

    /// The middle of a rounded rectangle, from pixel to pixel, clear of its corners and edges:
    /// from left to right, and from top to bottom.
    fn whole_pixels(&self, r: Rect, radius: f32) -> Option<((f32, f32), (f32, f32))> {
        let mut dpi = (96.0, 96.0);
        // SAFETY: live target; out-pointers outlive the call.
        unsafe { self.rt.GetDpi(&mut dpi.0, &mut dpi.1) };
        let k = dpi.0 / 96.0;
        let (ox, oy) = self.origin;
        let left = ((r.x + ox) * k).ceil() + 1.0;
        let right = ((r.right() + ox) * k).floor() - 1.0;
        let top = ((r.y + oy + radius) * k).ceil();
        let bottom = ((r.bottom() + oy - radius) * k).floor();
        (right > left && bottom > top).then_some((
            (left / k - ox, right / k - ox),
            (top / k - oy, bottom / k - oy),
        ))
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

    fn copied(&self, p: &Pixels, props: &D2D1_BITMAP_PROPERTIES) -> Option<ID2D1Bitmap> {
        let size = D2D_SIZE_U {
            width: p.width,
            height: p.height,
        };
        let pitch = p.width * 4;
        if p.data.len() != pitch as usize * p.height as usize {
            return None;
        }
        let data = Some(p.data.as_ptr().cast());
        // SAFETY: live target; `data` is `height` rows of `pitch` bytes (checked above) and,
        // like the properties, outlives the call, which copies it.
        unsafe { self.rt.CreateBitmap(size, data, pitch, props) }.ok()
    }

    fn bitmap(&mut self, img: &Image) -> Option<ID2D1Bitmap> {
        self.queue(16);
        if let Some(b) = img.copy.get(self.target_id) {
            return Some(b);
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: premultiplied_bgra(),
            dpiX: img.dpi,
            dpiY: img.dpi,
        };
        let b = match &img.source {
            // SAFETY: live target and WIC bitmap (premultiplied BGRA); `props` outlives the
            // call.
            image::Source::Wic(wic) => unsafe {
                self.rt.CreateBitmapFromWicBitmap(wic, Some(&props)).ok()?
            },
            image::Source::Kept(sheet, i) => self.copied(&sheet.pixels(*i)?, &props)?,
            image::Source::Once(p) => self.copied(&p.take()?, &props)?,
        };
        // One that can't be made again isn't let go of by itself.
        let once = matches!(img.source, image::Source::Once(_));
        img.copy.set(self.target_id, b.clone(), !once);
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

    /// Draws the part `src` (pixels) of an image scaled into `r`.
    pub fn image_part(&mut self, img: &Image, src: Rect, r: Rect, opacity: f32) {
        let Some(bitmap) = self.bitmap(img) else {
            return;
        };
        let k = 96.0 / img.dpi;
        let src = Rect::new(src.x * k, src.y * k, src.w * k, src.h * k);
        // SAFETY: as in `image`.
        unsafe {
            self.rt.DrawBitmap(
                &bitmap,
                Some(&r.d2d()),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&src.d2d()),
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
        self.queue(text.len());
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
