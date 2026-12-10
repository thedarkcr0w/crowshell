//! Shaped, per-pixel translucent shell surfaces (dock, tooltips, menus).
//!
//! Direct2D draws in software into a texture GDI can read ([`Target`]);
//! `UpdateLayeredWindow` (`ULW_ALPHA`) hands its premultiplied pixels to the window manager,
//! which also moves and sizes the window in the same call. Fully transparent pixels do not
//! take clicks, so the shadow margin around a shape passes clicks through only where it is
//! fully transparent. The window must have `WS_EX_LAYERED` and is never painted through
//! `WM_PAINT` (validate it with an empty `Win::paint`).
//!
//! Microsoft Learn: "Layered Windows", `UpdateLayeredWindow`, `IDXGISurface1::GetDC`.

use crow_win32::glass::{Pane, Shape};
use crow_win32::{PxRect, Win};
use windows::Win32::Foundation::{COLORREF, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindow, UpdateLayeredWindowIndirect,
};

use crate::glass;
use crate::target::{self, Target};
use crate::{Canvas, Color, Frame, Rect, Renderer, Result};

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

/// Drawing state for one layered window.
pub struct LayeredSurface {
    win: Win,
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
        let size = (rect.width() as u32, rect.height() as u32);
        if !self
            .target
            .as_ref()
            .is_some_and(|t| t.kept && t.size == size)
        {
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
        let Some(target) = self.target.as_ref() else {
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
        target.with_dc(|dc| unsafe {
            let screen = GetDC(None);
            let r = UpdateLayeredWindow(
                self.win.hwnd().raw(),
                Some(screen),
                Some(&dst),
                Some(&sz),
                Some(dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
            r
        })
    }

    pub fn frames(&self) -> u64 {
        self.frames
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
        let size = (w as u32, h as u32);
        let mut panels = Vec::new();
        let drawn = match self.target.take() {
            Some(mut t) => t.fit(size, dpi).map(|()| t),
            None => Target::texture(r, size, dpi),
        }
        .and_then(|mut t| {
            t.frame(None, None, |c| {
                c.glass = glass::get();
                c.clear(Color::TRANSPARENT);
                f(c);
                panels = core::mem::take(&mut c.panels);
            })?;
            Ok(t)
        });
        match drawn {
            Ok(t) => self.target = Some(t),
            Err(e) if target::lost(&e) => return Ok(Frame::DeviceLost),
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
        self.shown = None; // until all of it is there
        let square = (side as u32, side as u32);
        let mut t = match self.target.take() {
            Some(mut t) => t.fit(square, dpi).map(|()| t)?,
            None => Target::texture(r, square, dpi)?,
        };
        let dips = |px: i32| crow_win32::dpi::to_dips(px, dpi);
        for tile in tiles(&parts, (w, h), side) {
            let area = Rect::new(
                dips(tile.left),
                dips(tile.top),
                dips(tile.width()),
                dips(tile.height()),
            );
            let drawn = t.frame(Some((dips(w), dips(h))), None, |c| {
                c.set_origin(-area.x, -area.y);
                c.clear(Color::rgba(0, 0, 0, f32::from(empty) / 255.0));
                f(c, area);
            });
            match drawn {
                Ok(()) => {}
                Err(e) if target::lost(&e) => return Ok(Frame::DeviceLost),
                Err(e) => return Err(e),
            }
            let (x, y, tw, th) = (tile.left, tile.top, tile.width(), tile.height());
            // SAFETY: two live DCs; the tile lies inside both bitmaps.
            t.with_dc(|dc| unsafe { BitBlt(dib.dc, x, y, tw, th, Some(dc), 0, 0, SRCCOPY) })?;
        }
        self.target = Some(t);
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

    struct Nothing;

    impl crow_win32::WindowHandler for Nothing {
        fn on_message(&mut self, _: Win, _: crow_win32::Msg) -> Option<isize> {
            None
        }
    }

    /// Two windows that are never shown.
    #[test]
    fn layered_windows_take_frames() {
        use crow_win32::{Window, WindowClass, WindowKind, WindowOptions};
        let class = WindowClass::register("CrowShell.LayeredTest").unwrap();
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredDock,
            width_dips: 10.0,
            height_dips: 10.0,
            no_redirection_bitmap: false,
        };
        let window = || Window::create(&class, &opts, Box::new(Nothing)).unwrap();
        let r = Renderer::new().unwrap();
        let white = Color::rgba(255, 255, 255, 0.5);

        let w = window();
        let mut s = LayeredSurface::new(w.win());
        assert!(!s.present().unwrap());
        for side in [300, 310, 90] {
            let drawn = s.draw(&r, px(0, 0, side, 200), 96, |c| {
                c.fill_round_rect(Rect::new(5.0, 5.0, 50.0, 50.0), 8.0, white)
            });
            assert_eq!(drawn.unwrap(), Frame::Presented);
            assert!(s.present().unwrap());
        }

        let w = window();
        let mut p = LayeredParts::new(w.win());
        let (rect, icon) = (px(0, 0, 700, 400), Rect::new(600.0, 300.0, 60.0, 60.0));
        for (parts, tiles) in [(vec![icon; 5], 1), (vec![icon], 1), (vec![], 0)] {
            let mut n = 0;
            let drawn = p.draw(&r, rect, 96, 1, &parts, |c, area| {
                assert!(area.contains(icon.x, icon.y));
                c.fill_rect(icon, white);
                n += 1;
            });
            assert_eq!(drawn.unwrap(), Frame::Presented);
            assert_eq!(n, tiles);
            assert!(p.shows(rect, 96));
        }
    }
}
