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
use windows::Win32::UI::WindowsAndMessaging::{
    ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect,
};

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
        self.update(rect, None)?;
        Ok(true)
    }

    /// Hands the picture to the window manager; `dirty` is the part that changed since the
    /// last time (all of it if `None`).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-updatelayeredwindowindirect>
    fn update(&self, rect: PxRect, dirty: Option<RECT>) -> Result<()> {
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
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: screen,
                pptDst: &dst,
                psize: &sz,
                hdcSrc: dib.dc,
                pptSrc: &src,
                crKey: COLORREF(0),
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: dirty.as_ref().map_or(core::ptr::null(), |r| r),
            };
            let r = UpdateLayeredWindowIndirect(self.win.hwnd().raw(), &info).ok();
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
            let _ = self.update(pixel, None); // only the memory is at stake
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
        self.frame(r, rect, dpi, None, f)
    }

    /// Draws only `part` of the frame again (pixels, from the window's corner): `f` draws as
    /// for [`LayeredSurface::draw`] (but may leave out what is elsewhere), and nothing outside
    /// of `part` changes. [`Frame::DeviceLost`], without drawing, when there is no whole frame
    /// at `rect` yet.
    pub fn draw_part(
        &mut self,
        r: &Renderer,
        rect: PxRect,
        dpi: u32,
        part: PxRect,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Frame> {
        let there = self.last == Some(rect)
            && self.target.is_some()
            && self.dib.as_ref().map(|d| d.size) == Some((rect.width(), rect.height()));
        if !there {
            return Ok(Frame::DeviceLost);
        }
        self.frame(r, rect, dpi, Some(part), f)
    }

    fn frame(
        &mut self,
        r: &Renderer,
        rect: PxRect,
        dpi: u32,
        part: Option<PxRect>,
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
        let all = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        // A part's corner is a whole number of DIPs from the window's: everything then lands on
        // the same fractions of a pixel as in a whole frame (text is placed by them).
        let (mut a, mut b) = (dpi, crow_win32::dpi::BASE_DPI);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let step = (dpi / a.max(1)).max(1) as i32;
        let bounds = part.map_or(all, |p| RECT {
            left: p.left.clamp(0, w) / step * step,
            top: p.top.clamp(0, h) / step * step,
            right: p.right.clamp(0, w),
            bottom: p.bottom.clamp(0, h),
        });
        if bounds.left >= bounds.right || bounds.top >= bounds.bottom {
            return Ok(Frame::Empty);
        }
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
        // The target is the part: its corner is `bounds`' corner.
        canvas.base = (
            -crow_win32::dpi::to_dips(bounds.left, dpi),
            -crow_win32::dpi::to_dips(bounds.top, dpi),
        );
        canvas.set_origin(0.0, 0.0);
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
        self.update(rect, part.map(|_| bounds))?;
        self.frames += 1;
        Ok(Frame::Presented)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Align, Rect, TextStyle, WEIGHT_NORMAL};
    use crow_win32::{Msg, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};
    use windows::Win32::Graphics::Gdi::GetDIBits;

    struct Nothing;

    impl WindowHandler for Nothing {
        fn on_message(&mut self, _: Win, _: Msg) -> Option<isize> {
            None
        }
    }

    fn pixels(s: &LayeredSurface) -> Vec<u32> {
        let dib = s.dib.as_ref().expect("drawn");
        let (w, h) = dib.size;
        let mut out = vec![0u32; (w * h) as usize];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: live handles; `out` holds `h` rows of `w` 32-bit pixels, as asked for.
        let rows = unsafe {
            GetDIBits(
                dib.dc,
                dib.bitmap,
                0,
                h as u32,
                Some(out.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            )
        };
        assert_eq!(rows, h);
        out
    }

    /// Something like the dock: a shadow, a gradient, translucent cards and text.
    fn scene(c: &mut Canvas<'_>, font: &TextStyle, middle: &str) {
        let bar = Rect::new(20.0, 8.0, 360.0, 48.0);
        c.shadow(bar, 22.0, 4.0, 16.0, Color::rgba(0, 0, 0, 0.5));
        c.fill_round_rect(bar, 22.0, Color::rgba(30, 30, 34, 0.7));
        c.fill_round_rect_vgradient(
            bar,
            22.0,
            Color::rgba(255, 255, 255, 0.2),
            Color::rgba(255, 255, 255, 0.0),
        );
        for (i, text) in ["left", middle, "right"].into_iter().enumerate() {
            let card = Rect::new(30.0 + 115.0 * i as f32, 13.0, 108.0, 38.0);
            c.fill_round_rect(card, 15.0, Color::rgba(255, 255, 255, 0.08));
            let text: Vec<u16> = text.encode_utf16().collect();
            c.text(&text, font, card, Color::rgba(255, 255, 255, 1.0));
        }
    }

    #[test]
    fn a_part_drawn_again_is_what_drawing_all_would_make() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let class = WindowClass::register("CrowRender.LayeredTest").unwrap();
        let options = WindowOptions {
            title: "test".into(),
            kind: WindowKind::LayeredPopup, // created hidden, and stays so
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &options, Box::new(Nothing)).unwrap();
        let font = r
            .text_style("Segoe UI", 13.0, WEIGHT_NORMAL, Align::Center)
            .unwrap();
        for dpi in [96u32, 120, 144] {
            let px = |v: f32| (v * dpi as f32 / 96.0) as i32;
            let at = PxRect {
                left: 100,
                top: 100,
                right: 100 + px(400.0),
                bottom: 100 + px(64.0),
            };
            let mut part = LayeredSurface::new(window.win());
            part.draw(&r, at, dpi, |c| scene(c, &font, "before"))
                .unwrap();
            let before = pixels(&part);
            let card = PxRect {
                left: px(143.0),
                top: px(11.0),
                right: px(256.0),
                bottom: px(53.0),
            };
            part.draw_part(&r, at, dpi, card, |c| scene(c, &font, "after"))
                .unwrap();
            let mut all = LayeredSurface::popup(window.win());
            all.draw(&r, at, dpi, |c| scene(c, &font, "after")).unwrap();
            let (got, wanted) = (pixels(&part), pixels(&all));
            assert_ne!(before, wanted);
            let w = at.width() as usize;
            for (i, (g, n)) in got.iter().zip(&wanted).enumerate() {
                let off = (0..4).any(|k| {
                    let c = |v: u32| (v >> (k * 8) & 0xFF) as i32;
                    (c(*g) - c(*n)).abs() > 1
                });
                assert!(
                    !off,
                    "at {dpi} DPI, pixel {}, {}: {g:08x} {n:08x}",
                    i % w,
                    i / w
                );
            }
            all.put_away();
        }
        crate::forget_popups();
    }
}
