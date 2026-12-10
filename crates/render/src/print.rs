//! Printing with what windows are drawn with: each page is a list of drawing commands that
//! goes to the printer as it is, so writing stays writing (sharp, and to be searched in PDFs).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/direct2d/printing-and-command-lists>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/d2d1_1/nn-d2d1_1-id2d1printcontrol>

use crow_win32::printing::{IPrintDocumentPackageTarget, Setup};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_COLOR_SPACE_SRGB, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_PRINT_CONTROL_PROPERTIES,
    D2D1_PRINT_FONT_SUBSET_MODE_DEFAULT, ID2D1Factory1, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::Interface;

use crate::{Canvas, Color, Renderer, Result, next_target_id};

impl Renderer {
    /// Prints `pages` pages; `page` draws one of them, on white, in device-independent
    /// pixels of the sheet. Pages go as drawing commands, or else as pictures.
    pub fn print(
        &self,
        setup: &Setup,
        title: &str,
        pages: usize,
        mut page: impl FnMut(usize, &mut Canvas<'_>),
    ) -> Result<()> {
        if pages == 0 {
            return Ok(());
        }
        let target = setup.target(title);
        let first = target.and_then(|t| {
            let begun = self.print_commands(&t, setup, pages, &mut page);
            if begun.is_err() {
                // SAFETY: a live target; what reached the printer so far is dropped.
                let _ = unsafe { t.Cancel() };
            }
            begun
        });
        match first {
            Ok(()) => Ok(()),
            Err(e) => {
                eprintln!("printing pictures, as commands do not work: {e}");
                let (w, h) = (setup.sheet.w, setup.sheet.h);
                setup.pictures(title, pages, |i, pw, ph| {
                    let p = self.pixels(pw, ph, 96, |c| {
                        c.clear(Color::rgba(255, 255, 255, 1.0));
                        let k = (pw as f32 / w, ph as f32 / h);
                        c.scaled((0.0, 0.0), k, |c| page(i, c));
                    })?;
                    Ok(crow_win32::shell::Bgra {
                        width: p.width,
                        height: p.height,
                        data: p.data,
                    })
                })
            }
        }
    }

    fn print_commands(
        &self,
        target: &IPrintDocumentPackageTarget,
        setup: &Setup,
        pages: usize,
        page: &mut impl FnMut(usize, &mut Canvas<'_>),
    ) -> Result<()> {
        let factory: ID2D1Factory1 = self.d2d.cast()?;
        let mut d3d = None;
        let props = D2D1_PRINT_CONTROL_PROPERTIES {
            fontSubset: D2D1_PRINT_FONT_SUBSET_MODE_DEFAULT,
            // What can't be printed as it is becomes a picture so fine.
            rasterDPI: 300.0,
            colorSpace: D2D1_COLOR_SPACE_SRGB,
        };
        let size = D2D_SIZE_F {
            width: setup.sheet.w,
            height: setup.sheet.h,
        };
        // SAFETY: plain creations, whose out-pointers and structures outlive the calls; all
        // of it stays on this thread; every list is closed before it is printed, and the
        // control after the last.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            let d3d: ID3D11Device = d3d.ok_or_else(crow_win32::Error::empty)?;
            let device = factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
            let control = device.CreatePrintControl(self.wic()?, target, Some(&props))?;
            let context = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let brush = context.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?;
            let rt: ID2D1RenderTarget = context.cast()?;
            let id = next_target_id();
            for i in 0..pages {
                let list = context.CreateCommandList()?;
                context.SetTarget(&list);
                context.BeginDraw();
                let mut c = Canvas::new(&rt, &brush, id, (size.width, size.height));
                page(i, &mut c);
                context.EndDraw(None, None)?;
                context.SetTarget(None);
                list.Close()?;
                control.AddPage(&list, size, None, None, None)?;
            }
            control.Close()
        }
    }
}
