//! Shaped, per-pixel translucent shell surfaces (dock, tooltips, menus).
//!
//! Direct2D draws in software into a 32-bit premultiplied DIB section through an
//! `ID2D1DCRenderTarget`; `UpdateLayeredWindow` (`ULW_ALPHA`) hands the pixels to the window
//! manager, which also moves and sizes the window in the same call. Fully transparent pixels
//! do not take clicks, so the shadow margin around a shape passes clicks through only where it
//! is fully transparent. The window must have `WS_EX_LAYERED` and is never painted through
//! `WM_PAINT` (validate it with an empty `Win::paint`).
//!
//! Microsoft Learn: "Layered Windows", `UpdateLayeredWindow`, `ID2D1DCRenderTarget::BindDC`.

use std::rc::Rc;

use crow_win32::{PxRect, Win};
use windows::Win32::Foundation::{COLORREF, D2DERR_RECREATE_TARGET, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1DCRenderTarget,
    ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};

use crate::{
    Bitmaps, Canvas, Color, Frame, Renderer, Result, clear, device_of, popup_factory,
    premultiplied_bgra,
};

/// A memory DC with a selected top-down 32-bit DIB section.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    size: (i32, i32),
}

impl Dib {
    fn new(w: i32, h: i32) -> Result<Self> {
        // SAFETY: a null reference DC creates a memory DC compatible with the screen.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(crow_win32::Error::from_thread());
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // negative: top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = core::ptr::null_mut();
        // SAFETY: `bmi` and `bits` outlive the call; the section is owned by `Dib` and deleted
        // in Drop. On failure the DC is deleted here.
        let bitmap =
            match unsafe { CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) } {
                Ok(b) => b,
                Err(e) => {
                    // SAFETY: `dc` was created above and holds no selected objects of ours.
                    let _ = unsafe { DeleteDC(dc) };
                    return Err(e);
                }
            };
        // SAFETY: both handles are live; the previous object is restored in Drop.
        let previous = unsafe { SelectObject(dc, bitmap.into()) };
        Ok(Self {
            dc,
            bitmap,
            previous,
            size: (w, h),
        })
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: restores the DC's original bitmap before deleting ours, then the DC.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Target {
    bitmaps: Bitmaps,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
}

/// Drawing state for one layered window.
pub struct LayeredSurface {
    win: Win,
    /// A pop-up's factory, instead of the renderer's.
    popup: Option<Rc<ID2D1Factory>>,
    dib: Option<Dib>,
    target: Option<Target>,
    frames: u64,
    /// Whole-window opacity and vertical offset (physical pixels, down positive) applied when
    /// presenting: what an appear animation changes without redrawing.
    alpha: u8,
    dy: i32,
    /// Where the last frame was presented (before `dy`).
    last: Option<PxRect>,
}

impl LayeredSurface {
    pub fn new(win: Win) -> Self {
        Self {
            win,
            popup: None,
            dib: None,
            target: None,
            frames: 0,
            alpha: 255,
            dy: 0,
            last: None,
        }
    }

    /// For a window that comes and goes (a panel): drawn with resources that only pop-ups
    /// share, so that they can all go when none is showing (`forget_popups`).
    pub fn popup(win: Win) -> Self {
        Self {
            popup: popup_factory()
                .inspect_err(|e| eprintln!("pop-up drawn with the lasting resources: {e}"))
                .ok(),
            ..Self::new(win)
        }
    }

    /// Sets the opacity and vertical offset used from the next presentation on.
    pub fn set_presentation(&mut self, alpha: u8, dy: i32) {
        self.alpha = alpha;
        self.dy = dy;
    }

    /// Shows the last drawn frame again with the current opacity and offset, without drawing
    /// (cheap: one `UpdateLayeredWindow` with the same bitmap). False when nothing was drawn.
    pub fn present(&mut self) -> Result<bool> {
        let Some(rect) = self.last else {
            return Ok(false);
        };
        if self.dib.as_ref().map(|d| d.size) != Some((rect.width(), rect.height())) {
            return Ok(false);
        }
        self.update(rect)?;
        Ok(true)
    }

    fn update(&self, rect: PxRect) -> Result<()> {
        let Some(dib) = self.dib.as_ref() else {
            return Ok(());
        };
        let dst = POINT {
            x: rect.left,
            y: rect.top + self.dy,
        };
        let sz = SIZE {
            cx: rect.width(),
            cy: rect.height(),
        };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: self.alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the screen DC is released below on every path; all structs outlive the call;
        // the window is our own layered window.
        unsafe {
            let screen = GetDC(None);
            let r = UpdateLayeredWindow(
                self.win.hwnd().raw(),
                Some(screen),
                Some(&dst),
                Some(&sz),
                Some(dib.dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
            r
        }
    }

    /// Gives back what a window that was just hidden holds: the picture here, its copy inside
    /// Windows (as large as the window, so the window becomes one transparent pixel), and what
    /// drawing it left in the Direct2D device, which all of a thread's surfaces share (the
    /// emoji picker's glyphs alone are tens of megabytes; the others make again what they need
    /// at their next frame). Make a new surface when the window shows again.
    pub fn put_away(mut self) {
        self.dib = None;
        if let Some(at) = self.last
            && let Ok(dib) = Dib::new(1, 1)
        {
            self.dib = Some(dib);
            let pixel = PxRect {
                right: at.left + 1,
                bottom: at.top + 1,
                ..at
            };
            let _ = self.update(pixel); // only the memory is at stake
        }
        if let Some(t) = self.target.take() {
            let device = device_of(&t.rt);
            drop(t); // the target's own resources first
            clear(device);
        }
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    fn ensure(&mut self, r: &Renderer, w: i32, h: i32, dpi: u32) -> Result<()> {
        if self.dib.as_ref().map(|d| d.size) != Some((w, h)) {
            self.dib = None; // free the old section first
            self.dib = Some(Dib::new(w, h)?);
        }
        if self.target.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: premultiplied_bgra(),
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let factory = self.popup.as_deref().unwrap_or(&r.0.d2d);
            // SAFETY: `props` outlives the call.
            let rt = unsafe { factory.CreateDCRenderTarget(&props)? };
            // SAFETY: live target; grayscale text is required with per-pixel alpha.
            let brush = unsafe {
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                rt.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?
            };
            self.target = Some(Target {
                bitmaps: Bitmaps::default(),
                rt,
                brush,
            });
        }
        Ok(())
    }

    /// Draws one frame `rect.width()` x `rect.height()` physical pixels and shows it at `rect`
    /// (virtual-screen pixels), moving and sizing the window. Drawing is in DIPs at `dpi`.
    pub fn draw(
        &mut self,
        r: &Renderer,
        rect: PxRect,
        dpi: u32,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Frame> {
        let (w, h) = (rect.width(), rect.height());
        if w <= 0 || h <= 0 {
            return Ok(Frame::Empty);
        }
        self.ensure(r, w, h, dpi)?;
        let (Some(dib), Some(t)) = (self.dib.as_ref(), self.target.as_ref()) else {
            return Ok(Frame::Empty);
        };
        let bounds = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        // SAFETY: live target and memory DC; `bounds` outlives the call.
        unsafe {
            t.rt.BindDC(dib.dc, &bounds)?;
            t.rt.SetDpi(dpi as f32, dpi as f32);
        }
        let size = (
            crow_win32::dpi::to_dips(w, dpi),
            crow_win32::dpi::to_dips(h, dpi),
        );
        let mut canvas = Canvas::new(&t.rt, &t.brush, &t.bitmaps, size);
        // SAFETY: BeginDraw/EndDraw are paired because `f` cannot unwind.
        unsafe { t.rt.BeginDraw() };
        canvas.clear(Color::TRANSPARENT);
        f(&mut canvas);
        // SAFETY: as above.
        match unsafe { t.rt.EndDraw(None, None) } {
            Ok(()) => {}
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                self.target = None;
                return Ok(Frame::DeviceLost);
            }
            Err(e) => return Err(e),
        }

        self.last = Some(rect);
        self.update(rect)?;
        self.frames += 1;
        Ok(Frame::Presented)
    }
}
