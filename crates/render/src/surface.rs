//! A normal window drawn through an `ID2D1HwndRenderTarget`.

use crow_win32::Win;
use windows::Win32::Foundation::D2DERR_RECREATE_TARGET;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_HARDWARE,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};

use crate::{Backend, Canvas, Color, Frame, Renderer, Result, next_target_id, premultiplied_bgra};

struct Target {
    id: u64,
    rt: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    size: (u32, u32),
    dpi: u32,
}

/// Drawing state for one window.
pub struct Surface {
    win: Win,
    backend: Backend,
    target: Option<Target>,
    frames: u64,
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

    fn ensure_target(&mut self, r: &Renderer) -> Result<&Target> {
        let size = self.win.client_size_px();
        let dpi = self.win.dpi();
        if self.target.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: match self.backend {
                    Backend::Hardware => D2D1_RENDER_TARGET_TYPE_HARDWARE,
                    Backend::Software => D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                },
                pixelFormat: premultiplied_bgra(),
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
                id: next_target_id(),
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

    /// Draws one frame, and with `CROWSHELL_TRACE_FRAMES` set reports on stderr when it was
    /// shown and how long it took to draw (for `docs/measurements`). Call only from `WM_PAINT`, inside [`Win::paint`].
    pub fn draw(&mut self, r: &Renderer, f: impl FnOnce(&mut Canvas<'_>)) -> Result<Frame> {
        let (w, h) = self.win.client_size_px();
        if w == 0 || h == 0 {
            return Ok(Frame::Empty);
        }
        let started = self.trace.then(std::time::Instant::now);
        let dpi = self.win.dpi();
        let t = self.ensure_target(r)?;
        let size = (
            crow_win32::dpi::to_dips(w as i32, dpi),
            crow_win32::dpi::to_dips(h as i32, dpi),
        );
        let mut canvas = Canvas::new(&t.rt, &t.brush, t.id, size);
        // SAFETY: live target; BeginDraw/EndDraw are paired because `f` cannot unwind.
        unsafe { t.rt.BeginDraw() };
        f(&mut canvas);
        // SAFETY: as above.
        let end = unsafe { t.rt.EndDraw(None, None) };
        match end {
            Ok(()) => {
                self.frames += 1;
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
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                self.target = None;
                Ok(Frame::DeviceLost)
            }
            Err(e) => Err(e),
        }
    }
}
