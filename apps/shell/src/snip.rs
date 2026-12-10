//! The screenshot tool (replaces Snipping Tool's Win+Shift+S and Print Screen): the monitor
//! under the cursor freezes and dims; drag to select a region, click to take the window under
//! the cursor, Enter for the whole screen, Esc or a right-click to cancel. The picture goes to
//! the clipboard (so clipboard history keeps it too) and into Pictures\Screenshots as a PNG.
//!
//! Its own window (an opaque topmost popup over one monitor) and handler: the dock posts
//! [`SHOW`] with the monitor in the [`Mailbox`]; the tool posts [`SAVED`] (wparam 1 when the
//! file was written) or [`CLOSED`] back.

use std::cell::RefCell;
use std::rc::Rc;

use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Pixels, Rect, Renderer, Surface, TextStyle,
};
use crow_win32::msg::*;
use crow_win32::shell::Bgra;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

use crate::theme::*;

pub const SHOW: u32 = WM_APP + 120;
/// Posted to the dock after a capture: wparam 1 when the PNG was saved, 0 when only copied.
pub const SAVED: u32 = WM_APP + 121;
pub const CLOSED: u32 = WM_APP + 122;

pub struct Request {
    /// The monitor to capture, virtual-screen pixels.
    pub monitor: PxRect,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

pub struct Snip {
    mailbox: Mailbox,
    renderer: Renderer,
    hint: TextStyle,
    size_label: TextStyle,
    surface: Option<Surface>,
    reply_to: Option<Win>,
    monitor: PxRect,
    /// The frozen screen: pixels and the image drawn from them.
    shot: Option<(Bgra, Image)>,
    /// Visible windows on this monitor, topmost first, in DIPs relative to it.
    windows: Vec<Rect>,
    /// Drag start and current point, DIPs.
    drag: Option<((f32, f32), (f32, f32))>,
    cursor: (f32, f32),
    visible: bool,
    /// Device pixels per DIP of the monitor shown.
    dpi_scale: f32,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn norm(a: (f32, f32), b: (f32, f32)) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

/// The frozen screen with the image drawn from it, for a monitor at `d` DPI.
fn shot(r: &Renderer, px: Bgra, d: u32) -> crow_render::Result<(Bgra, Image)> {
    let (width, height) = (px.width, px.height);
    // The pixels (15 MB of them at 2560 x 1440) are lent, not copied.
    let pixels = Pixels {
        width,
        height,
        data: px.data,
    };
    let image = r.image_from_pixels(&pixels, d as f32)?;
    let px = Bgra {
        width,
        height,
        data: pixels.data,
    };
    Ok((px, image))
}

/// Copies the part of `src` inside `r` (pixels, clamped).
fn crop(src: &Bgra, r: PxRect) -> Option<Bgra> {
    let l = r.left.clamp(0, src.width as i32) as usize;
    let t = r.top.clamp(0, src.height as i32) as usize;
    let rr = r.right.clamp(0, src.width as i32) as usize;
    let b = r.bottom.clamp(0, src.height as i32) as usize;
    if rr <= l || b <= t {
        return None;
    }
    let stride = src.width as usize * 4;
    let mut data = Vec::with_capacity((rr - l) * (b - t) * 4);
    for y in t..b {
        data.extend_from_slice(&src.data[y * stride + l * 4..y * stride + rr * 4]);
    }
    Some(Bgra {
        width: (rr - l) as u32,
        height: (b - t) as u32,
        data,
    })
}

/// `Pictures\Screenshots\Screenshot 2026-12-07 172233.png` (a number added if it exists).
fn screenshot_path() -> Option<std::path::PathBuf> {
    let pictures = crow_win32::files::known_folder(crow_win32::files::Known::Pictures)?;
    let dir = std::path::PathBuf::from(pictures).join("Screenshots");
    std::fs::create_dir_all(&dir).ok()?;
    let t = crow_win32::clock::now();
    let stem = format!(
        "Screenshot {:04}-{:02}-{:02} {:02}{:02}{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    );
    let mut p = dir.join(format!("{stem}.png"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}).png"));
        n += 1;
    }
    Some(p)
}

impl Snip {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            hint: r.text_style(FONT, 12.5, N, Align::Center)?,
            size_label: r.text_style(FONT, 11.5, S, Align::Center)?,
            renderer: r,
            mailbox,
            surface: None,
            reply_to: None,
            monitor: PxRect::default(),
            shot: None,
            windows: Vec::new(),
            drag: None,
            cursor: (0.0, 0.0),
            visible: false,
            dpi_scale: 1.0,
        })
    }

    fn show(&mut self, win: Win) {
        let Some(req) = self.mailbox.borrow_mut().take() else {
            return;
        };
        self.reply_to = Some(req.reply_to);
        self.monitor = req.monitor;
        // The picture is taken before the overlay appears.
        let Some(px) = crow_win32::capture::screen(req.monitor) else {
            eprintln!("screenshot: capture failed");
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
            return;
        };
        win.place(req.monitor, true);
        let d = win.dpi();
        let Ok(shot) = shot(&self.renderer, px, d) else {
            eprintln!("screenshot: could not make the picture");
            return;
        };
        self.shot = Some(shot);
        // Windows to offer under the cursor: visible bounds, topmost first, on this monitor.
        let m = req.monitor;
        self.windows = crow_win32::toplevel::enumerate()
            .into_iter()
            .filter(|h| {
                crow_win32::toplevel::eligibility(*h) == crow_win32::toplevel::Eligibility::Listed
                    && !h.is_minimized()
            })
            .filter_map(crow_win32::dwm::frame_bounds)
            .filter(|r| {
                r.right > m.left && r.left < m.right && r.bottom > m.top && r.top < m.bottom
            })
            .map(|r| {
                let x = dpi::to_dips(r.left.max(m.left) - m.left, d);
                let y = dpi::to_dips(r.top.max(m.top) - m.top, d);
                let rr = dpi::to_dips(r.right.min(m.right) - m.left, d);
                let b = dpi::to_dips(r.bottom.min(m.bottom) - m.top, d);
                Rect::new(x, y, rr - x, b - y)
            })
            .collect();
        self.drag = None;
        self.visible = true;
        if self.surface.is_none() {
            // In software: a frame takes 4 ms at 2560 x 1440, and the graphics driver, once
            // loaded, would keep 50 MB and 20 threads in the dock for good.
            self.surface = Some(Surface::new(win, Backend::Software));
        }
        if !win.show_and_activate() {
            eprintln!("screenshot: activation refused");
        }
        win.invalidate();
    }

    fn close(&mut self, win: Win, notify: bool) {
        if !self.visible {
            return;
        }
        self.visible = false;
        win.release_capture();
        win.set_visible(false);
        self.shot = None;
        if let Some(s) = self.surface.take() {
            s.put_away();
        }
        self.windows.clear();
        self.drag = None;
        if notify && let Some(to) = self.reply_to {
            to.post(CLOSED, 0, 0);
        }
    }

    fn size(&self, win: Win) -> (f32, f32) {
        let d = win.dpi();
        (
            dpi::to_dips(self.monitor.width(), d),
            dpi::to_dips(self.monitor.height(), d),
        )
    }

    /// The window under the cursor (topmost first).
    fn window_at(&self, x: f32, y: f32) -> Option<Rect> {
        self.windows.iter().copied().find(|r| r.contains(x, y))
    }

    /// The part that will be taken, which stays bright: the drag, or the window under the cursor.
    fn focus(&self) -> Option<Rect> {
        match self.drag {
            Some((a, b)) => Some(norm(a, b)),
            None => self.window_at(self.cursor.0, self.cursor.1),
        }
    }

    /// Copies and saves the part of the frozen screen in `r` (DIPs), then closes.
    fn take(&mut self, win: Win, r: Rect) {
        let d = win.dpi();
        let pr = PxRect {
            left: dpi::to_px(r.x, d),
            top: dpi::to_px(r.y, d),
            right: dpi::to_px(r.right(), d),
            bottom: dpi::to_px(r.bottom(), d),
        };
        let Some(part) = self.shot.as_ref().and_then(|(px, _)| crop(px, pr)) else {
            self.close(win, true);
            return;
        };
        let dib = crow_win32::capture::to_dib(&part);
        if let Err(e) = crow_win32::clipboard::set_dib(win, &dib) {
            eprintln!("screenshot: not copied: {e}");
        }
        let saved = self.save_png(&part);
        self.close(win, false);
        if let Some(to) = self.reply_to {
            to.post(SAVED, usize::from(saved), 0);
        }
    }

    fn save_png(&self, part: &Bgra) -> bool {
        let Some(path) = screenshot_path() else {
            return false;
        };
        let pixels = Pixels {
            width: part.width,
            height: part.height,
            data: part.data.clone(),
        };
        let Ok(img) = self.renderer.image_from_pixels(&pixels, 96.0) else {
            return false;
        };
        let (w, h) = (part.width, part.height);
        let r = self
            .renderer
            .snapshot(w, h, 96, &path.to_string_lossy(), |c| {
                c.image(&img, Rect::new(0.0, 0.0, w as f32, h as f32), 1.0);
            });
        if let Err(e) = &r {
            eprintln!("screenshot: not saved: {e}");
        }
        r.is_ok()
    }

    fn paint(&mut self, win: Win) {
        let size = self.size(win);
        let Some(mut surface) = self.surface.take() else {
            win.paint(|| ());
            return;
        };
        let r = win.paint(|| surface.draw(&self.renderer, |c| self.draw(c, size)));
        self.surface = Some(surface);
        match r {
            Ok(Frame::DeviceLost) => win.invalidate(),
            Ok(_) => {}
            Err(e) => eprintln!("screenshot draw failed: {e}"),
        }
    }

    fn draw(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let (w, h) = size;
        let full = Rect::new(0.0, 0.0, w, h);
        if let Some((_, img)) = &self.shot {
            c.image(img, full, 1.0);
        }
        let dim = Color::rgba(0, 0, 0, 0.45);
        match self.focus() {
            Some(r) if r.w >= 1.0 && r.h >= 1.0 => {
                c.fill_rect(Rect::new(0.0, 0.0, w, r.y), dim);
                c.fill_rect(Rect::new(0.0, r.bottom(), w, h - r.bottom()), dim);
                c.fill_rect(Rect::new(0.0, r.y, r.x, r.h), dim);
                c.fill_rect(Rect::new(r.right(), r.y, w - r.right(), r.h), dim);
                c.stroke_round_rect(r.inset(-1.0, -1.0), 2.0, ACCENT, 2.0);
                if self.drag.is_some() {
                    let label = format!("{:.0} × {:.0}", r.w * self.scale(), r.h * self.scale());
                    let lw = 96.0;
                    let ly = if r.bottom() + 34.0 < h {
                        r.bottom() + 8.0
                    } else {
                        r.y - 32.0
                    };
                    let chip = Rect::new(r.x, ly.max(4.0), lw, 24.0);
                    c.fill_round_rect(chip, 12.0, MENU);
                    c.text(&utf16(&label), &self.size_label, chip, TEXT);
                }
            }
            _ => c.fill_rect(full, dim),
        }
        // The hint, top center.
        if self.drag.is_none() {
            let text = "Drag to select  ·  Click a window  ·  Enter for the whole screen  ·  Esc to cancel";
            let tw = self.renderer.measure(&utf16(text), &self.hint) + 40.0;
            let chip = Rect::new((w - tw) / 2.0, 24.0, tw, 40.0);
            c.shadow(chip, 20.0, 4.0, 16.0, Color::rgba(0, 0, 0, 0.4));
            c.fill_round_rect(chip, 20.0, MENU);
            c.stroke_round_rect(chip.inset(0.5, 0.5), 19.5, BORDER, 1.0);
            c.text(&utf16(text), &self.hint, chip, TEXT);
        }
    }

    /// Picture pixels per DIP (the picture is the monitor at its own scale).
    fn scale(&self) -> f32 {
        self.dpi_scale
    }

    fn point(win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }
}

impl WindowHandler for Snip {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            SHOW => {
                self.show(win);
                self.dpi_scale = win.dpi() as f32 / 96.0;
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                self.paint(win);
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.close(win, true);
                }
                None
            }
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_ESCAPE.0 {
                    self.close(win, true);
                } else if k == VK_RETURN.0 {
                    let (w, h) = self.size(win);
                    self.take(win, Rect::new(0.0, 0.0, w, h));
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let p = Self::point(win, &m);
                self.drag = Some((p, p));
                win.set_capture();
                Some(0)
            }
            WM_MOUSEMOVE => {
                let p = Self::point(win, &m);
                let before = self.focus();
                self.cursor = p;
                if let Some((a, _)) = self.drag {
                    self.drag = Some((a, p));
                }
                // Nothing else follows the cursor.
                if self.focus() != before {
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                win.release_capture();
                let p = Self::point(win, &m);
                let Some((a, _)) = self.drag.take() else {
                    return Some(0);
                };
                let r = norm(a, p);
                if r.w >= 4.0 && r.h >= 4.0 {
                    self.take(win, r);
                } else if let Some(w) = self.window_at(p.0, p.1) {
                    self.take(win, w);
                } else {
                    win.invalidate();
                }
                Some(0)
            }
            WM_RBUTTONUP => {
                self.close(win, true);
                Some(0)
            }
            _ => None,
        }
    }
}

/// Captures a monitor (the secondary one when there is one, so a check never covers the
/// user's main screen), draws the overlay with a region selected, and also writes that
/// region as `<path>-region.png` through the same save code as a real capture.
pub fn snapshot(path: &str) -> crow_win32::Result<()> {
    let m = crow_win32::monitor::secondary()
        .or_else(crow_win32::monitor::primary)
        .ok_or_else(crow_win32::Error::empty)?;
    let mut s = Snip::new(Default::default())?;
    s.monitor = m.monitor;
    let px = crow_win32::capture::screen(m.monitor).ok_or_else(crow_win32::Error::empty)?;
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    s.shot = Some(shot(&s.renderer, px, d)?);
    s.dpi_scale = d as f32 / 96.0;
    let size = (
        dpi::to_dips(m.monitor.width(), d),
        dpi::to_dips(m.monitor.height(), d),
    );
    let sel = Rect::new(size.0 * 0.25, size.1 * 0.25, size.0 * 0.4, size.1 * 0.35);
    s.drag = Some(((sel.x, sel.y), (sel.right(), sel.bottom())));
    let (w, h) = (m.monitor.width() as u32, m.monitor.height() as u32);
    s.renderer.snapshot(w, h, d, path, |c| s.draw(c, size))?;
    let pr = PxRect {
        left: dpi::to_px(sel.x, d),
        top: dpi::to_px(sel.y, d),
        right: dpi::to_px(sel.right(), d),
        bottom: dpi::to_px(sel.bottom(), d),
    };
    if let Some(part) = s.shot.as_ref().and_then(|(p, _)| crop(p, pr)) {
        let region = format!("{}-region.png", path.trim_end_matches(".png"));
        let pixels = Pixels {
            width: part.width,
            height: part.height,
            data: part.data,
        };
        let img = s.renderer.image_from_pixels(&pixels, 96.0)?;
        let (pw, ph) = (pixels.width, pixels.height);
        s.renderer.snapshot(pw, ph, 96, &region, |c| {
            c.image(&img, Rect::new(0.0, 0.0, pw as f32, ph as f32), 1.0);
        })?;
        println!("screenshot region {region} ({pw} x {ph})");
    }
    println!("screenshot snapshot {path}");
    Ok(())
}
