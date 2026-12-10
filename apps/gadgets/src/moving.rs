//! A picture that moves: a window right over a gadget's own, drawn by the graphics card from
//! a thread of its own ([`crow_render::Composed`]). The gadget's window below it takes the
//! mouse, and what stands still.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use crow_render::{Canvas, Composed, Frame};
use crow_win32::msg::WM_PAINT;
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

use crate::gadget::Kit;

const CLASS: &str = "CrowShell.GadgetPicture";

struct PictureWindow;

impl WindowHandler for PictureWindow {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        (m.id == WM_PAINT).then(|| {
            win.paint(|| ());
            0
        })
    }
}

/// The window and its thread. Dropped, it waits for the thread.
pub struct Moving {
    owner: Win,
    end: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// After the thread, which draws in it.
    _window: Window,
}

impl Moving {
    /// `run` draws into the window until the flag says to end, and sleeps (`park`) when
    /// there is nothing to do.
    pub fn start(
        owner: Win,
        run: impl FnOnce(Win, &AtomicBool) -> crow_win32::Result<()> + Send + 'static,
    ) -> crow_win32::Result<Self> {
        let class = WindowClass::register(CLASS)?;
        let opts = WindowOptions {
            title: "Gadget".into(),
            kind: WindowKind::Picture { over: owner.hwnd() },
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: true,
        };
        let window = Window::create(&class, &opts, Box::new(PictureWindow))?;
        owner.set_picture(Some(window.win().hwnd()));
        let end = Arc::new(AtomicBool::new(false));
        let (picture, its) = (window.win(), end.clone());
        let thread = std::thread::Builder::new()
            .name("picture".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                if let Err(e) = run(picture, &its) {
                    eprintln!("moving picture: {e}");
                }
            });
        Ok(Self {
            owner,
            end,
            thread: thread.ok(),
            _window: window,
        })
    }

    pub fn wake(&self) {
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        self.owner.set_picture(None);
        self.end.store(true, SeqCst);
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Where the gadget is in its window (DIPs), and the DPI it is drawn at: what it and its
/// picture must agree on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spot {
    pub origin: (f32, f32),
    pub dpi: f32,
}

impl Default for Spot {
    fn default() -> Self {
        Self {
            origin: (0.0, 0.0),
            dpi: 96.0,
        }
    }
}

/// What a thread draws with; made when it is first needed.
#[derive(Default)]
pub struct Brush(Option<(Kit, Composed)>);

impl Brush {
    pub fn is_made(&self) -> bool {
        self.0.is_some()
    }

    pub fn kit(&self) -> Option<&Kit> {
        self.0.as_ref().map(|m| &m.0)
    }

    /// Lets go of everything; the window is empty then.
    pub fn drop(&mut self) {
        self.0 = None;
    }

    /// Draws a picture in the window, as the gadget would be drawn at its place.
    pub fn show(
        &mut self,
        win: Win,
        at: Spot,
        f: impl Fn(&mut Canvas<'_>, &Kit),
    ) -> crow_win32::Result<()> {
        let m = match &mut self.0 {
            Some(m) => m,
            None => self.0.insert((Kit::new()?, Composed::new(win))),
        };
        let size = win.client_size_px();
        for _ in 0..2 {
            let kit = &m.0;
            let r = m.1.draw(&kit.r, size, at.dpi.round() as u32, |c| {
                c.moved(at.origin.0, at.origin.1, |c| f(c, kit));
            })?;
            if r != Frame::DeviceLost {
                break;
            }
        }
        Ok(())
    }
}
