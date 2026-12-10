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

use core::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use crow_win32::glass::{Pane, Shape};
use crow_win32::{PxRect, Win};
use windows::Win32::Foundation::{COLORREF, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect,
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

/// Where a layered window's target is.
#[derive(Default)]
struct Slot {
    it: RefCell<Option<Target>>,
    /// When it was drawn on last.
    at: Cell<Option<Instant>>,
}

impl Slot {
    fn put(&self, t: Option<Target>) {
        self.at.set(t.is_some().then(Instant::now));
        *self.it.borrow_mut() = t;
    }

    /// The size and DPI of the last frame, if it is still there.
    fn kept(&self) -> Option<((u32, u32), u32)> {
        let t = self.it.borrow();
        t.as_ref().filter(|t| t.kept).map(|t| (t.size, t.dpi))
    }
}

thread_local! {
    /// This thread's that are [`LayeredSurface::seldom`] drawn.
    static SELDOM: RefCell<Vec<Weak<Slot>>> = const { RefCell::new(Vec::new()) };
    static FIRST_DRAWN: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// When a window of this thread's that wasn't seen yet was drawn last, for measuring how long
/// panels take to open.
pub fn first_drawn() -> Option<Instant> {
    FIRST_DRAWN.get()
}

/// After this long without a frame, one that is seldom drawn gives back what it is drawn on.
const SELDOM_MS: u64 = 3000;

/// Gives back what those that weren't drawn for a while are drawn on. In how many
/// milliseconds there may be more.
pub(crate) fn put_by() -> Option<u32> {
    let mut more = None;
    SELDOM.with_borrow(|all| {
        for s in all.iter().filter_map(Weak::upgrade) {
            let Some(at) = s.at.get() else { continue };
            let left = Duration::from_millis(SELDOM_MS).saturating_sub(at.elapsed());
            if left.is_zero() {
                s.put(None);
            } else {
                let ms = left.as_millis() as u32 + 1;
                more = Some(more.map_or(ms, |m: u32| m.max(ms)));
            }
        }
    });
    more
}

/// Drawing state for one layered window.
pub struct LayeredSurface {
    win: Win,
    /// What it is drawn on, with the last frame; gone after a while for one that is
    /// [`LayeredSurface::seldom`] drawn.
    target: Rc<Slot>,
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
            target: Rc::default(),
            frames: 0,
            alpha: 255,
            dy: 0,
            last: None,
            pane: None,
            shapes: Vec::new(),
        }
    }

    /// For a window that stays and is seldom drawn (a gadget, a note): what it is drawn on is
    /// given back some seconds after. [`LayeredSurface::draw_part`] and
    /// [`LayeredSurface::present`] have nothing to go on then, and say so.
    pub fn seldom(win: Win) -> Self {
        let s = Self::new(win);
        SELDOM.with_borrow_mut(|all| {
            all.retain(|s| s.strong_count() > 0);
            all.push(Rc::downgrade(&s.target));
        });
        s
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
        let there = self.target.kept();
        if there.is_none_or(|(s, _)| s != size) {
            return Ok(false);
        }
        self.update(rect, None)?;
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

    /// Hands the last frame to the window manager; `dirty` is the part of it that changed
    /// since the last time (all of it if `None`).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-updatelayeredwindowindirect>
    fn update(&self, rect: PxRect, dirty: Option<RECT>) -> Result<()> {
        match &*self.target.it.borrow() {
            Some(target) => target.with_dc(|dc| self.hand_over(dc, rect, dirty)),
            None => Ok(()),
        }
    }

    /// Makes the window the pixels of `dc`, at `rect`.
    fn hand_over(&self, dc: HDC, rect: PxRect, dirty: Option<RECT>) -> Result<()> {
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
        // SAFETY: the screen DC is released below on every path; all structs `info` points to
        // outlive the call; the window is our own layered window.
        unsafe {
            let screen = GetDC(None);
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: screen,
                pptDst: &dst,
                psize: &sz,
                hdcSrc: dc,
                pptSrc: &src,
                crKey: COLORREF(0),
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: dirty.as_ref().map_or(core::ptr::null(), |d| d),
            };
            let r = UpdateLayeredWindowIndirect(self.win.hwnd().raw(), &info).ok();
            ReleaseDC(None, screen);
            r
        }
    }

    /// Gives back what a window that was just hidden holds: the glass behind it, the picture
    /// here, and its copy inside Windows, which is as large as the window, so the window
    /// becomes one transparent pixel. Make a new surface when it shows again.
    pub fn put_away(mut self) {
        self.pane = None;
        self.target.put(None);
        if let Some(at) = self.last
            && let Ok(dib) = Dib::new(1, 1)
        {
            let pixel = PxRect {
                right: at.left + 1,
                bottom: at.top + 1,
                ..at
            };
            let _ = self.hand_over(dib.dc, pixel, None); // only the memory is at stake
        }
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
        let drawn = match self.target.it.take() {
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
            Ok(t) => self.target.put(Some(t)),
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
        self.update(rect, None)?;
        self.place_glass();
        crate::FIRST_FRAME.mark("first layered frame");
        if self.frames == 0 {
            FIRST_DRAWN.set(Some(Instant::now()));
        }
        self.frames += 1;
        Ok(Frame::Presented)
    }

    /// Draws only `part` (DIPs) of the frame again: `f` draws as for [`LayeredSurface::draw`]
    /// (but may leave out what is elsewhere), and nothing outside of `part` changes.
    /// [`Frame::DeviceLost`], without drawing, when there is no whole frame at `rect` yet.
    pub fn draw_part(
        &mut self,
        rect: PxRect,
        dpi: u32,
        part: Rect,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Frame> {
        let (w, h) = (rect.width(), rect.height());
        let there =
            self.last == Some(rect) && self.target.kept() == Some(((w as u32, h as u32), dpi));
        let Some(mut t) = self.target.it.take().filter(|_| there) else {
            return Ok(Frame::DeviceLost);
        };
        // Out to whole pixels.
        let k = dpi as f32 / 96.0;
        let dirty = RECT {
            left: ((part.x * k).floor() as i32).clamp(0, w),
            top: ((part.y * k).floor() as i32).clamp(0, h),
            right: ((part.right() * k).ceil() as i32).clamp(0, w),
            bottom: ((part.bottom() * k).ceil() as i32).clamp(0, h),
        };
        let dips = |px: i32| crow_win32::dpi::to_dips(px, dpi);
        let clip = Rect::new(
            dips(dirty.left),
            dips(dirty.top),
            dips(dirty.right - dirty.left),
            dips(dirty.bottom - dirty.top),
        );
        if clip.w <= 0.0 || clip.h <= 0.0 {
            self.target.put(Some(t));
            return Ok(Frame::Empty);
        }
        let drawn = t.frame(None, Some(clip), |c| {
            c.glass = glass::get();
            c.clear(Color::TRANSPARENT);
            f(c);
        });
        match drawn {
            Ok(()) => self.target.put(Some(t)),
            Err(e) if target::lost(&e) => return Ok(Frame::DeviceLost),
            Err(e) => return Err(e),
        }
        self.update(rect, Some(dirty))?;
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

    fn pixels(s: &LayeredSurface) -> Vec<u32> {
        let t = s.target.it.borrow();
        let t = t.as_ref().expect("drawn");
        let (w, h) = (t.size.0 as i32, t.size.1 as i32);
        let dib = Dib::new(w, h).unwrap();
        // SAFETY: two live DCs of at least that size; afterwards the section's `w` x `h`
        // pixels are only read.
        unsafe {
            t.with_dc(|dc| BitBlt(dib.dc, 0, 0, w, h, Some(dc), 0, 0, SRCCOPY))
                .unwrap();
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            core::slice::from_raw_parts(dib.bits, (w * h) as usize).to_vec()
        }
    }

    /// Something like the dock: a shadow, a gradient, translucent cards and text.
    fn scene(c: &mut Canvas<'_>, font: &crate::TextStyle, middle: &str) {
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
        use crow_win32::{Window, WindowClass, WindowKind, WindowOptions};
        let r = Renderer::new().unwrap();
        let class = WindowClass::register("CrowShell.LayeredPartTest").unwrap();
        let options = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup, // created hidden, and stays so
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &options, Box::new(Nothing)).unwrap();
        let font = r
            .text_style("Segoe UI", 13.0, crate::WEIGHT_NORMAL, crate::Align::Center)
            .unwrap();
        for dpi in [96u32, 120, 144] {
            let at = px(0, 0, 400 * dpi as i32 / 96, 64 * dpi as i32 / 96);
            let card = Rect::new(144.0, 12.0, 110.0, 40.0);
            let mut part = LayeredSurface::new(window.win());
            let early = part.draw_part(at, dpi, card, |_| ()).unwrap();
            assert_eq!(early, Frame::DeviceLost, "nothing to draw a part of");
            part.draw(&r, at, dpi, |c| scene(c, &font, "before"))
                .unwrap();
            let before = pixels(&part);
            part.draw_part(at, dpi, card, |c| scene(c, &font, "after"))
                .unwrap();
            let mut all = LayeredSurface::new(window.win());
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
    }

    /// What gives memory back changes nothing that is seen.
    #[test]
    fn resting_changes_no_pixel() {
        use crow_win32::{Window, WindowClass, WindowKind, WindowOptions};
        let r = Renderer::new().unwrap();
        let class = WindowClass::register("CrowShell.LayeredRestTest").unwrap();
        let options = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup, // created hidden, and stays so
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &options, Box::new(Nothing)).unwrap();
        let font = r
            .text_style("Segoe UI", 13.0, crate::WEIGHT_NORMAL, crate::Align::Center)
            .unwrap();
        let (at, card) = (px(0, 0, 400, 64), Rect::new(144.0, 12.0, 110.0, 40.0));
        let mut s = LayeredSurface::seldom(window.win());
        s.draw(&r, at, 96, |c| {
            scene(c, &font, "a name that does not fit in it")
        })
        .unwrap();
        let before = pixels(&s);
        target::rest();
        assert_eq!(pixels(&s), before);
        s.draw_part(at, 96, card, |c| {
            scene(c, &font, "a name that does not fit in it")
        })
        .unwrap();
        assert_eq!(pixels(&s).len(), before.len());
        // After a while there is nothing to draw a part of.
        s.target
            .at
            .set(Instant::now().checked_sub(Duration::from_secs(9)));
        target::rest();
        assert!(s.target.kept().is_none() && !s.present().unwrap());
        let part = s.draw_part(at, 96, card, |_| ()).unwrap();
        assert_eq!(part, Frame::DeviceLost);
        s.draw(&r, at, 96, |c| {
            scene(c, &font, "a name that does not fit in it")
        })
        .unwrap();
        assert_eq!(pixels(&s), before);
    }

    /// Under something opaque, it doesn't matter whether there is a shadow.
    #[test]
    fn a_shadow_around_is_the_shadow() {
        use crow_win32::{Window, WindowClass, WindowKind, WindowOptions};
        let r = Renderer::new().unwrap();
        let class = WindowClass::register("CrowShell.LayeredShadowTest").unwrap();
        let options = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup, // created hidden, and stays so
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &options, Box::new(Nothing)).unwrap();
        for (dpi, rect) in [
            (96u32, Rect::new(28.0, 28.0, 200.0, 120.0)),
            (120, Rect::new(28.0, 28.0, 201.0, 121.0)),
            (144, Rect::new(28.5, 27.0, 200.0, 60.0)),
            (168, Rect::new(28.0, 28.0, 200.0, 30.0)), // all of it corners
        ] {
            let at = px(0, 0, 260 * dpi as i32 / 96, 190 * dpi as i32 / 96);
            let black = Color::rgba(0, 0, 0, 0.45);
            let solid = Color::rgba(30, 60, 90, 1.0);
            let mut plain = LayeredSurface::new(window.win());
            plain
                .draw(&r, at, dpi, |c| {
                    c.shadow(rect, 20.0, 8.0, 28.0, black);
                    c.fill_round_rect(rect, 20.0, solid);
                })
                .unwrap();
            let mut around = LayeredSurface::new(window.win());
            around
                .draw(&r, at, dpi, |c| {
                    c.shadow_around(rect, 20.0, 8.0, 28.0, black);
                    c.fill_round_rect(rect, 20.0, solid);
                })
                .unwrap();
            assert_eq!(pixels(&plain), pixels(&around), "at {dpi} DPI");
        }
    }
}
