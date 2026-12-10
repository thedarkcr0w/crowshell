//! A normal window, drawn on a [`Target`]. In software the target keeps its pixels, so
//! [`Surface::draw_part`] can draw and copy only what changed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use crow_win32::Win;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT, IDXGIDevice3};
use windows::Win32::Graphics::Gdi::{BitBlt, GetDC, ReleaseDC, SRCCOPY};
use windows::core::Interface;

use crate::target::{self, Output, Target};
use crate::{Backend, Canvas, Frame, Rect, Renderer, Result};

/// Drawing state for one window.
pub struct Surface {
    win: Win,
    backend: Backend,
    target: Option<Target>,
    frames: u64,
    gpu: Gpu,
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
            gpu: Gpu::Wanted,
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
    /// minimized: most of what such a process keeps in memory is this. The copies of images
    /// drawn on this thread, too.
    pub fn release(&mut self) {
        crate::copies::release(|_| true);
        self.trim();
        self.target = None;
        crate::rest::later();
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
        // What the driver's thread holds on to is let go of when there is a device here.
        let mut loaded = None;
        if matches!(&self.gpu, Gpu::Loading(l) if l.done()) {
            loaded = Some(core::mem::replace(&mut self.gpu, Gpu::There));
            self.target = None;
        }
        let backend = match self.gpu {
            Gpu::There => self.backend,
            _ => Backend::Software,
        };
        let drawn = match &mut self.target {
            Some(t) => t.fit((w, h), dpi),
            None => {
                Target::of_window(r, self.win, backend, (w, h), dpi).map(|t| self.target = Some(t))
            }
        };
        drop(loaded);
        let drawn = drawn.and_then(|()| match &mut self.target {
            Some(t) => paint(t, self.win, part, f),
            None => Ok(()),
        });
        match drawn {
            Ok(()) => {
                self.frames += 1;
                crate::FIRST_FRAME.mark("first frame");
                if self.backend == Backend::Hardware && matches!(self.gpu, Gpu::Wanted) {
                    self.gpu = Loading::start(self.win).map_or(Gpu::There, Gpu::Loading);
                }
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
            Err(e) if target::lost(&e) => {
                self.target = None;
                Ok(Frame::DeviceLost)
            }
            Err(e) => {
                self.target = None;
                Err(e)
            }
        }
    }
}

/// Loading the graphics driver takes longer than the rest of an app's start: until it is there,
/// a window that is to be drawn by the GPU is drawn in software, which looks the same.
enum Gpu {
    Wanted,
    Loading(Loading),
    There,
}

/// A thread that loads the graphics driver, and then has the window drawn again.
struct Loading {
    ready: Arc<AtomicBool>,
    /// Dropped when the window has its own device: until then the thread keeps the driver.
    _keep: Sender<()>,
}

impl Loading {
    fn start(win: Win) -> Option<Self> {
        let ready = Arc::new(AtomicBool::new(false));
        let (keep, kept) = channel::<()>();
        let there = ready.clone();
        let load = move || {
            let device = target::load_driver();
            there.store(true, Ordering::Release);
            win.invalidate();
            let _ = kept.recv_timeout(Duration::from_secs(5));
            drop(device);
        };
        let spawned = std::thread::Builder::new().name("gpu".into()).spawn(load);
        spawned.ok().map(|_| Self { ready, _keep: keep })
    }

    fn done(&self) -> bool {
        self.ready.load(Ordering::Acquire)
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
    t.frame(None, Some(area), |c| f(c, area))?;
    show(t, win, px)
}

/// Shows the part `px` of the frame just drawn.
fn show(t: &Target, win: Win, px: RECT) -> Result<()> {
    if let Output::Chain(c) = &t.output {
        // SAFETY: live swap chain; waits for the display's refresh, as a window should.
        return unsafe { c.Present(1, DXGI_PRESENT(0)).ok() };
    }
    t.with_dc(|from| {
        let hwnd = win.hwnd().raw();
        let (x, y) = (px.left, px.top);
        let (w, h) = (px.right - x, px.bottom - y);
        // SAFETY: the window's DC is released below; `from` is live for the call.
        unsafe {
            let to = GetDC(Some(hwnd));
            let r = BitBlt(to, x, y, w, h, Some(from), x, y, SRCCOPY);
            ReleaseDC(Some(hwnd), to);
            r
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use crow_win32::{Msg, Window, WindowClass, WindowHandler, WindowOptions};
    use windows::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, GetPixel, SelectObject,
    };

    struct Nothing;

    impl WindowHandler for Nothing {
        fn on_message(&mut self, _: Win, _: Msg) -> Option<isize> {
            None
        }
    }

    /// A pixel of the last frame, as (red, green, blue).
    fn pixel(s: &Surface, x: i32, y: i32) -> (u8, u8, u8) {
        // SAFETY: a live DC.
        let c = s
            .target
            .as_ref()
            .unwrap()
            .with_dc(|dc| Ok(unsafe { GetPixel(dc, x, y).0 }));
        let c = c.unwrap();
        (c as u8, (c >> 8) as u8, (c >> 16) as u8)
    }

    /// The same pixel with its alpha, premultiplied (0xAARRGGBB), as it arrives where
    /// `BitBlt` copies it to: another 32-bit bitmap, as a window's own is.
    fn copied(s: &Surface, x: i32, y: i32) -> u32 {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 1,
            biHeight: -1,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut bits = core::ptr::null_mut();
        // SAFETY: a memory DC and a one-pixel section of ours, read once GDI is done with it
        // and deleted at the end.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bitmap =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let before = SelectObject(dc, bitmap.into());
            let target = s.target.as_ref().unwrap();
            let copy = |from| BitBlt(dc, 0, 0, 1, 1, Some(from), x, y, SRCCOPY);
            target.with_dc(copy).unwrap();
            let _ = GdiFlush();
            let pixel = *bits.cast::<u32>();
            SelectObject(dc, before);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            pixel
        }
    }

    fn hidden_window(class: &WindowClass) -> Window {
        let opts = WindowOptions {
            title: String::new(),
            kind: Default::default(),
            width_dips: 300.0,
            height_dips: 200.0,
            no_redirection_bitmap: false,
        };
        Window::create(class, &opts, Box::new(Nothing)).unwrap()
    }

    /// Glass and Mica show through what is transparent: the alpha must arrive, and drawing a
    /// part again must not add a translucent background to the one already there.
    #[test]
    fn transparency_stays_as_it_is() {
        let class = WindowClass::register("CrowShell.SurfaceTest.Glass").unwrap();
        let window = hidden_window(&class);
        let r = Renderer::new().unwrap();
        let mut s = Surface::new(window.win(), Backend::Software);
        let tint = Color::rgba(20, 20, 24, 0.35);
        let card = Color::rgba(255, 255, 255, 0.5);
        let k = window.win().dpi() as f32 / 96.0;
        let at = |x: f32| (x * k) as i32;
        let draw = |c: &mut Canvas<'_>, _: Rect| {
            c.clear(tint);
            c.fill_rect(Rect::new(100.0, 0.0, 100.0, 200.0), card);
        };
        s.draw_part(&r, None, draw).unwrap();
        let first = (
            copied(&s, at(20.0), at(50.0)),
            copied(&s, at(150.0), at(50.0)),
        );
        assert_eq!(first.0 >> 24, 89, "{:08x}", first.0); // 35 %
        assert_eq!(first.0 >> 16 & 0xFF, 7, "{:08x}", first.0); // 20 x 35 %: premultiplied
        assert!((171..=174).contains(&(first.1 >> 24)), "{:08x}", first.1); // 35 %, then 50 %
        for _ in 0..5 {
            let part = Rect::new(0.0, 40.0, 300.0, 20.0);
            s.draw_part(&r, Some(part), draw).unwrap();
        }
        let again = (
            copied(&s, at(20.0), at(50.0)),
            copied(&s, at(150.0), at(50.0)),
        );
        assert_eq!(first, again);
        // And wholly see-through.
        s.draw(&r, |c| c.clear(Color::TRANSPARENT)).unwrap();
        assert_eq!(copied(&s, at(20.0), at(50.0)), 0);
    }

    /// Large fills that skip the blending look as if they had not.
    #[test]
    fn backgrounds_look_the_same_without_blending() {
        let class = WindowClass::register("CrowShell.SurfaceTest.Base").unwrap();
        let window = hidden_window(&class);
        let r = Renderer::new().unwrap();
        let base = Color::rgba(20, 20, 24, 0.35);
        let panel = Color::rgba(8, 8, 12, 0.55);
        let pane = Rect::new(8.0, 46.0, 284.0, 130.5);
        let frame = |quick: bool| {
            let mut s = Surface::new(window.win(), Backend::Software);
            s.draw(&r, |c| {
                if quick {
                    c.clear(Color::TRANSPARENT);
                    c.fill_rect(Rect::new(0.0, 0.0, 300.0, 200.0), base);
                    c.fill_round_rect_on_base(pane, 12.0, panel);
                } else {
                    c.clear(base);
                    c.fill_round_rect(pane, 12.0, panel);
                }
            })
            .unwrap();
            let mut v = Vec::new();
            for y in (0..window.win().client_size_px().1 as i32).step_by(3) {
                v.extend([2, 9, 10, 14, 150, 290, 291].map(|x| copied(&s, x, y)));
            }
            v
        };
        for (a, b) in frame(true).into_iter().zip(frame(false)) {
            let near = a
                .to_le_bytes()
                .into_iter()
                .zip(b.to_le_bytes())
                .all(|(x, y)| x.abs_diff(y) <= 1);
            assert!(near, "{a:08x} {b:08x}");
        }
    }

    /// The window is never shown.
    #[test]
    fn a_part_is_drawn_and_the_rest_kept() {
        let class = WindowClass::register("CrowShell.SurfaceTest").unwrap();
        let window = hidden_window(&class);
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
