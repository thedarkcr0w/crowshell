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

use crow_win32::glass::{Pane, Shape};
use crow_win32::{PxRect, Win};
use windows::Win32::Foundation::{COLORREF, D2DERR_RECREATE_TARGET, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1DCRenderTarget,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindow, UpdateLayeredWindowIndirect,
};

use crate::glass;
use crate::{Canvas, Color, Frame, Rect, Renderer, Result, next_target_id, premultiplied_bgra};

/// A memory DC with a selected top-down 32-bit DIB section.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    size: (i32, i32),
    bits: *mut u32,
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
            bits: bits.cast(),
        })
    }

    /// Sets every pixel.
    fn fill(&mut self, pixel: u32) {
        let n = self.size.0 as usize * self.size.1 as usize;
        // SAFETY: the section holds `n` 32-bit pixels, lives as long as `self`, and GDI has
        // nothing queued for it (nothing was drawn yet).
        unsafe { core::slice::from_raw_parts_mut(self.bits, n) }.fill(pixel);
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
    id: u64,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
}

impl Target {
    fn new(r: &Renderer, dpi: u32) -> Result<Self> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: premultiplied_bgra(),
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        // SAFETY: `props` outlives the call.
        let rt = unsafe { r.d2d.CreateDCRenderTarget(&props)? };
        // SAFETY: live target; grayscale text is required with per-pixel alpha.
        let brush = unsafe {
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?
        };
        Ok(Self {
            id: next_target_id(),
            rt,
            brush,
        })
    }
}

/// Drawing state for one layered window.
pub struct LayeredSurface {
    win: Win,
    dib: Option<Dib>,
    target: Option<Target>,
    frames: u64,
    /// Whole-window opacity and vertical offset (physical pixels, down positive) applied when
    /// presenting: what an appear animation changes without redrawing.
    alpha: u8,
    dy: i32,
    /// Where the last frame was presented (before `dy`).
    last: Option<PxRect>,
    /// The blurred glass behind it while Aero-glass is on, and where it is.
    pane: Option<Pane>,
    shapes: Vec<Shape>,
}

impl LayeredSurface {
    pub fn new(win: Win) -> Self {
        Self {
            win,
            dib: None,
            target: None,
            frames: 0,
            alpha: 255,
            dy: 0,
            last: None,
            pane: None,
            shapes: Vec::new(),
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
        self.place_glass();
        Ok(true)
    }

    /// Blurred glass behind the panels drawn in the last frame, or none.
    fn place_glass(&mut self) {
        if self.shapes.is_empty() || !glass::get().is_some_and(|g| g.blurs()) {
            self.pane = None;
            return;
        }
        if self.pane.is_none() {
            self.pane = Pane::behind(self.win)
                .inspect_err(|e| eprintln!("glass unavailable: {e}"))
                .ok();
        }
        if let Some(p) = &mut self.pane
            && let Err(e) = p.set(&self.shapes, self.alpha)
        {
            eprintln!("glass: {e}");
        }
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

    pub fn frames(&self) -> u64 {
        self.frames
    }

    fn ensure(&mut self, r: &Renderer, w: i32, h: i32, dpi: u32) -> Result<()> {
        if self.dib.as_ref().map(|d| d.size) != Some((w, h)) {
            self.dib = None; // free the old section first
            self.dib = Some(Dib::new(w, h)?);
        }
        if self.target.is_none() {
            self.target = Some(Target::new(r, dpi)?);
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
        let mut canvas = Canvas::new(&t.rt, &t.brush, t.id, size);
        // SAFETY: BeginDraw/EndDraw are paired because `f` cannot unwind.
        unsafe { t.rt.BeginDraw() };
        canvas.glass = glass::get();
        canvas.clear(Color::TRANSPARENT);
        f(&mut canvas);
        let panels = core::mem::take(&mut canvas.panels);
        // SAFETY: as above.
        match unsafe { t.rt.EndDraw(None, None) } {
            Ok(()) => {}
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                self.target = None;
                return Ok(Frame::DeviceLost);
            }
            Err(e) => return Err(e),
        }

        let px = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
        self.shapes = panels
            .into_iter()
            .map(|(p, radius)| Shape {
                rect: PxRect {
                    left: px(p.x),
                    top: px(p.y),
                    right: px(p.right()),
                    bottom: px(p.bottom()),
                },
                radius: radius * dpi as f32 / 96.0,
            })
            .collect();
        self.last = Some(rect);
        self.update(rect)?;
        self.place_glass();
        self.frames += 1;
        Ok(Frame::Presented)
    }
}

/// Drawing state for a layered window as big as the desktop, on which little changes at a
/// time. Windows keeps the window's pixels; here there are none between frames, and a frame
/// draws and hands over only the parts that changed (`UpdateLayeredWindowIndirect` with a
/// dirty rectangle), one tile at a time, so Direct2D's own copy stays small too.
///
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-updatelayeredwindowinfo>
pub struct LayeredParts {
    win: Win,
    target: Option<Target>,
    /// What the window shows: its place, and at which DPI it was drawn.
    shown: Option<(PxRect, u32)>,
}

/// Pixels on a side of the tiles [`LayeredParts`] draws: small ones for an icon or two, which
/// is nearly always all there is; bigger ones where that takes fewer (and not much bigger:
/// Direct2D keeps some of the memory).
const TILES: [i32; 2] = [128, 256];

impl LayeredParts {
    pub fn new(win: Win) -> Self {
        Self {
            win,
            target: None,
            shown: None,
        }
    }

    /// Whether the window shows a frame at `rect` and `dpi`, so that drawing what changed is
    /// enough.
    pub fn shows(&self, rect: PxRect, dpi: u32) -> bool {
        self.shown == Some((rect, dpi))
    }

    /// The next frame is drawn whole.
    pub fn forget(&mut self) {
        self.shown = None;
    }

    /// Draws `parts` (DIPs; where anything is, or with [`LayeredParts::shows`], where it
    /// changed) of a window at `rect` (virtual-screen pixels). The rest keeps what it shows,
    /// or becomes `empty`: black with that little opacity. `f` is called for each tile with
    /// the part of the window it covers, which it must draw completely.
    pub fn draw(
        &mut self,
        r: &Renderer,
        rect: PxRect,
        dpi: u32,
        empty: u8,
        parts: &[Rect],
        mut f: impl FnMut(&mut Canvas<'_>, Rect),
    ) -> Result<Frame> {
        let (w, h) = (rect.width(), rect.height());
        if w <= 0 || h <= 0 {
            return Ok(Frame::Empty);
        }
        let whole = !self.shows(rect, dpi);
        let side = tile_side(parts, dpi);
        let parts = pieces(parts, (w, h), dpi, side);
        if !whole && parts.is_empty() {
            return Ok(Frame::Presented);
        }
        // Its memory is only touched where something is drawn.
        let mut dib = Dib::new(w, h)?;
        if whole {
            dib.fill(u32::from(empty) << 24);
        }
        if self.target.is_none() {
            self.target = Some(Target::new(r, dpi)?);
        }
        let Some(t) = &self.target else {
            return Ok(Frame::Empty);
        };
        let dips = |px: i32| crow_win32::dpi::to_dips(px, dpi);
        for tile in tiles(&parts, (w, h), side) {
            let area = Rect::new(
                dips(tile.left),
                dips(tile.top),
                dips(tile.width()),
                dips(tile.height()),
            );
            let bounds = RECT {
                left: tile.left,
                top: tile.top,
                right: tile.right,
                bottom: tile.bottom,
            };
            // SAFETY: live target and memory DC; `bounds` outlives the call and lies inside
            // the DC's bitmap.
            unsafe {
                t.rt.BindDC(dib.dc, &bounds)?;
                t.rt.SetDpi(dpi as f32, dpi as f32);
            }
            let mut canvas = Canvas::new(&t.rt, &t.brush, t.id, (dips(w), dips(h)));
            // SAFETY: BeginDraw/EndDraw are paired because `f` cannot unwind.
            unsafe { t.rt.BeginDraw() };
            canvas.set_origin(-area.x, -area.y);
            canvas.clear(Color::rgba(0, 0, 0, f32::from(empty) / 255.0));
            f(&mut canvas, area);
            // SAFETY: as above.
            match unsafe { t.rt.EndDraw(None, None) } {
                Ok(()) => {}
                Err(e) => {
                    self.target = None;
                    self.shown = None;
                    return match e.code() {
                        D2DERR_RECREATE_TARGET => Ok(Frame::DeviceLost),
                        _ => Err(e),
                    };
                }
            }
        }
        self.shown = None; // until all of it is there
        if whole {
            self.update(&dib, rect, None)?;
        } else {
            for p in &parts {
                self.update(&dib, rect, Some(*p))?;
            }
        }
        self.shown = Some((rect, dpi));
        Ok(Frame::Presented)
    }

    fn update(&self, dib: &Dib, rect: PxRect, dirty: Option<PxRect>) -> Result<()> {
        let dst = POINT {
            x: rect.left,
            y: rect.top,
        };
        let size = SIZE {
            cx: rect.width(),
            cy: rect.height(),
        };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dirty = dirty.map(|d| RECT {
            left: d.left,
            top: d.top,
            right: d.right,
            bottom: d.bottom,
        });
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &dst,
            psize: &size,
            hdcSrc: dib.dc,
            pptSrc: &src,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: dirty.as_ref().map_or(core::ptr::null(), |d| d),
        };
        // SAFETY: every struct `info` points to outlives the call; the window is our own
        // layered window.
        unsafe { UpdateLayeredWindowIndirect(self.win.hwnd().raw(), &info) }.ok()
    }
}

/// The size of tiles to draw `parts` in.
fn tile_side(parts: &[Rect], dpi: u32) -> i32 {
    let longest = parts.iter().map(|p| p.w.max(p.h)).fold(0.0, f32::max);
    // Parts grow by a pixel at most on each side (see [`pieces`]).
    let px = (longest * dpi as f32 / 96.0) as i32 + 2;
    let [.., biggest] = TILES;
    if parts.len() > 4 {
        return biggest;
    }
    TILES.into_iter().find(|t| px <= *t).unwrap_or(biggest)
}

/// `parts` in pixels, inside a surface of `size`, none bigger than a tile.
fn pieces(parts: &[Rect], size: (i32, i32), dpi: u32, side: i32) -> Vec<PxRect> {
    let scale = dpi as f32 / 96.0;
    let mut out: Vec<PxRect> = Vec::new();
    for p in parts {
        let left = ((p.x * scale).floor() as i32).max(0);
        let top = ((p.y * scale).floor() as i32).max(0);
        let right = ((p.right() * scale).ceil() as i32).min(size.0);
        let bottom = ((p.bottom() * scale).ceil() as i32).min(size.1);
        for y in (top..bottom).step_by(side as usize) {
            for x in (left..right).step_by(side as usize) {
                out.push(PxRect {
                    left: x,
                    top: y,
                    right: (x + side).min(right),
                    bottom: (y + side).min(bottom),
                });
            }
        }
    }
    out
}

/// Tiles that cover all the pieces: all of one size, inside the surface where that is bigger.
fn tiles(pieces: &[PxRect], size: (i32, i32), side: i32) -> Vec<PxRect> {
    let mut out: Vec<PxRect> = Vec::new();
    let inside = |p: &PxRect, t: &PxRect| {
        p.left >= t.left && p.top >= t.top && p.right <= t.right && p.bottom <= t.bottom
    };
    for p in pieces {
        if out.iter().any(|t| inside(p, t)) {
            continue;
        }
        let left = p.left.min(size.0 - side).max(0);
        let top = p.top.min(size.1 - side).max(0);
        out.push(PxRect {
            left,
            top,
            right: (left + side).min(size.0),
            bottom: (top + side).min(size.1),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(left: i32, top: i32, right: i32, bottom: i32) -> PxRect {
        PxRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn parts_become_pixels_of_tile_size_at_most() {
        let size = (5120, 1440);
        let p = pieces(&[Rect::new(10.2, 20.0, 75.0, 98.5)], size, 96, 512);
        assert_eq!(p, [px(10, 20, 86, 119)]);
        // At 150 %, and cut at the edges.
        let p = pieces(&[Rect::new(-5.0, 900.0, 20.0, 100.0)], size, 144, 512);
        assert_eq!(p, [px(0, 1350, 23, 1440)]);
        let p = pieces(&[Rect::new(0.0, 0.0, 700.0, 1440.0)], size, 96, 512);
        assert_eq!(p.len(), 6);
        assert_eq!(p[5], px(512, 1024, 700, 1440));
        assert!(pieces(&[Rect::new(6000.0, 0.0, 10.0, 10.0)], size, 96, 512).is_empty());
    }

    #[test]
    fn tiles_fit_what_changed() {
        let cell = Rect::new(3459.0, 195.0, 77.0, 100.0);
        assert_eq!(tile_side(&[cell, cell], 96), 128);
        assert_eq!(tile_side(&[cell, cell], 144), 256);
        assert_eq!(tile_side(&[Rect::new(0.0, 0.0, 2000.0, 3.0)], 96), 256);
        assert_eq!(tile_side(&[cell; 80], 96), 256);
    }

    #[test]
    fn tiles_cover_the_pieces_inside_the_surface() {
        let size = (5120, 1440);
        let near = [px(100, 100, 175, 198), px(175, 100, 250, 198)];
        assert_eq!(tiles(&near, size, 512), [px(100, 100, 612, 612)]);
        let corner = [px(5050, 1400, 5120, 1440)];
        assert_eq!(tiles(&corner, size, 512), [px(4608, 928, 5120, 1440)]);
        // A surface smaller than a tile.
        assert_eq!(
            tiles(&[px(5, 5, 20, 20)], (300, 200), 512),
            [px(0, 0, 300, 200)]
        );
    }
}
