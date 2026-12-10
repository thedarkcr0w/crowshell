//! A see-through window that the graphics card draws and the window manager composes: for
//! what moves all the time. Frames cost the processor next to nothing, as neither the pixels
//! nor their transparency pass through it (a layered window's do). The window must have
//! `WS_EX_NOREDIRECTIONBITMAP`; it may belong to another thread.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgifactory2-createswapchainforcomposition>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dcomp/nf-dcomp-dcompositioncreatedevice>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dcomp/nf-dcomp-idcompositiondevice-createtargetforhwnd>

use crow_win32::Win;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT, IDXGIDevice, IDXGISwapChain1};
use windows::core::Interface;

use crate::target::{self, Output, Target};
use crate::{Canvas, Color, Frame, Renderer, Result};

/// What frames are drawn with. Stays on the thread that made it.
pub struct Composed {
    win: Win,
    made: Option<Made>,
}

struct Made {
    target: Target,
    /// Keep the window's picture where it is.
    _device: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
}

impl Made {
    fn new(r: &Renderer, win: Win, size: (u32, u32), dpi: u32) -> Result<Self> {
        let target = Target::composed(r, size, dpi)?;
        let Output::Chain(chain) = &target.output else {
            return Err(crow_win32::Error::empty());
        };
        let chain = chain.clone();
        // SAFETY: live device and swap chain, and our own window; the interfaces are
        // released on drop.
        unsafe {
            let dxgi: IDXGIDevice = target.device.d3d.cast()?;
            let device: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let to = device.CreateTargetForHwnd(win.hwnd().raw(), true)?;
            let visual = device.CreateVisual()?;
            visual.SetContent(&chain)?;
            to.SetRoot(&visual)?;
            device.Commit()?;
            Ok(Self {
                target,
                _device: device,
                _target: to,
                _visual: visual,
            })
        }
    }

    fn chain(&self) -> Option<&IDXGISwapChain1> {
        match &self.target.output {
            Output::Chain(c) => Some(c),
            Output::Copy(..) => None,
        }
    }
}

impl Composed {
    pub fn new(win: Win) -> Self {
        Self { win, made: None }
    }

    /// Draws a frame of so many pixels and shows it.
    pub fn draw(
        &mut self,
        r: &Renderer,
        size: (u32, u32),
        dpi: u32,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Frame> {
        if size.0 == 0 || size.1 == 0 {
            return Ok(Frame::Empty);
        }
        let drawn = match self.made.take() {
            Some(mut m) => m.target.fit(size, dpi).map(|()| m),
            None => Made::new(r, self.win, size, dpi),
        }
        .and_then(|mut m| {
            m.target.frame(None, None, |c| {
                c.clear(Color::TRANSPARENT);
                f(c);
            })?;
            if let Some(chain) = m.chain() {
                // SAFETY: a live swap chain.
                unsafe { chain.Present(0, DXGI_PRESENT(0)).ok()? };
            }
            Ok(m)
        });
        match drawn {
            Ok(m) => {
                self.made = Some(m);
                Ok(Frame::Presented)
            }
            Err(e) if target::lost(&e) => Ok(Frame::DeviceLost),
            Err(e) => Err(e),
        }
    }
}
