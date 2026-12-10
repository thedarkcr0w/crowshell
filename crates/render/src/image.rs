//! Device-independent images (icons, backdrops), decoding, and offscreen snapshots.

use core::cell::RefCell;
use std::sync::Arc;

use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICBitmapFrameEncode, IWICBitmapSource,
    WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut, WICConvertBitmapSource,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::core::{Interface, PCWSTR};

use crate::copies::Copy;
use crate::kept::Sheet;
use crate::target::Target;
use crate::{Canvas, Color, Renderer, Result, next_target_id, premultiplied_bgra};

/// A device-independent bitmap, such as a window icon. Not `Send` (COM objects of the UI
/// thread's apartment).
pub struct Image {
    pub(crate) source: Source,
    size: (u32, u32),
    /// Pixels per inch the image is meant for: 96 for icons (one pixel per DIP), the surface
    /// DPI for backdrops made to match a window pixel for pixel.
    pub(crate) dpi: f32,
    pub(crate) copy: Copy,
}

/// Where an image's pixels are.
pub(crate) enum Source {
    Wic(IWICBitmap),
    /// In a file, until it is drawn.
    Kept(Arc<Sheet>, usize),
    /// Only with Direct2D, once it was drawn.
    Once(RefCell<Option<Pixels>>),
}

impl Image {
    pub(crate) fn new(wic: IWICBitmap, dpi: f32) -> Self {
        let (mut w, mut h) = (0, 0);
        // SAFETY: live bitmap; out-pointers outlive the call.
        let _ = unsafe { wic.GetSize(&mut w, &mut h) };
        Self::of(Source::Wic(wic), (w, h), dpi)
    }

    fn of(source: Source, size: (u32, u32), dpi: f32) -> Self {
        Self {
            source,
            size,
            dpi,
            copy: Copy::default(),
        }
    }

    /// One of the pictures of a file, which takes no memory while it isn't drawn.
    pub fn from_kept(sheet: &Arc<Sheet>, i: usize, dpi: f32) -> Option<Self> {
        let held = sheet.items().get(i)?;
        let size = (held.width, held.height);
        let there = size.0 > 0 && size.1 > 0;
        there.then(|| Self::of(Source::Kept(sheet.clone(), i), size, dpi))
    }

    /// A picture that is handed on to Direct2D when it is drawn, so that there is one copy of
    /// it and not two (what is behind a panel: large, and made again in a moment). It can't be
    /// drawn any more once the device it was drawn with is lost, or after [`Image::release`].
    pub fn once(p: Pixels, dpi: f32) -> Self {
        let size = (p.width, p.height);
        Self::of(Source::Once(RefCell::new(Some(p))), size, dpi)
    }

    /// Lets go of the copy made for drawing it; the next time it is drawn makes another.
    pub fn release(&self) {
        self.copy.release();
    }

    /// A copy of its pixels.
    pub fn pixels(&self) -> Option<Pixels> {
        let wic = match &self.source {
            Source::Wic(b) => b,
            Source::Kept(sheet, i) => return sheet.pixels(*i),
            Source::Once(p) => return p.borrow().clone(),
        };
        let (width, height) = self.size;
        let mut data = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: a live bitmap of premultiplied BGRA (all images are); `data` has room for
        // all of its rows of `width * 4` bytes.
        unsafe {
            wic.CopyPixels(core::ptr::null(), width * 4, &mut data)
                .ok()?
        };
        Some(Pixels {
            width,
            height,
            data,
        })
    }

    /// Size in pixels.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }
}

/// Premultiplied BGRA pixels, rows `width * 4` bytes apart.
#[derive(Clone, Debug, Default)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Renderer {
    /// Copies an icon's pixels into a device-independent image (premultiplied BGRA, 96 DPI).
    pub fn image_from_icon(&self, icon: &crow_win32::icon::Icon) -> Result<Image> {
        let wic = self.wic()?;
        // SAFETY: `wic` is live. CreateBitmapFromHICON copies the icon's pixels, so the icon
        // may be destroyed afterwards; a stale handle makes it fail.
        let bitmap = unsafe {
            let source = wic.CreateBitmapFromHICON(icon.raw())?;
            self.to_pbgra_bitmap(&source.cast()?)?
        };
        Ok(Image::new(bitmap, 96.0))
    }

    /// Wraps premultiplied BGRA pixels as an image meant for `dpi`.
    pub fn image_from_pixels(&self, p: &Pixels, dpi: f32) -> Result<Image> {
        let wic = self.wic()?;
        // SAFETY: the buffer holds `height` rows of `width * 4` bytes (checked by WIC against
        // the stride and length passed by the binding); WIC copies it.
        let bitmap = unsafe {
            wic.CreateBitmapFromMemory(
                p.width,
                p.height,
                &GUID_WICPixelFormat32bppPBGRA,
                p.width * 4,
                &p.data,
            )?
        };
        Ok(Image::new(bitmap, dpi))
    }

    /// Decodes a picture file's bytes (a cover an app gives), no larger than `max` pixels
    /// either way.
    pub fn decode_bytes(&self, bytes: &[u8], max: u32) -> Result<Pixels> {
        let wic = self.wic()?;
        // SAFETY: `bytes` outlives the stream made over it and everything that reads from it
        // (all released in this block); the pixel buffer holds `h` rows of `w * 4` bytes.
        unsafe {
            let stream = wic.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let decoder = wic.CreateDecoderFromStream(
                &stream,
                core::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            let (w, h) = crate::fit_within((w, h), (max, max));
            let scaler = wic.CreateBitmapScaler()?;
            scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
            let converter = wic.CreateFormatConverter()?;
            converter.Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            let mut data = vec![0u8; (w * h * 4) as usize];
            converter.CopyPixels(core::ptr::null(), w * 4, &mut data)?;
            Ok(Pixels {
                width: w,
                height: h,
                data,
            })
        }
    }

    /// Pixel size of an image file.
    pub fn file_image_size(&self, path: &str) -> Result<(u32, u32)> {
        let wic = self.wic()?;
        let path = crow_win32::wide(path);
        // SAFETY: the path is NUL-terminated; decoder and frame are released on drop.
        unsafe {
            let decoder = wic.CreateDecoderFromFilename(
                PCWSTR(path.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            Ok((w, h))
        }
    }

    /// Decodes an image file scaled to `scaled` pixels and returns only the `crop` rectangle
    /// (x, y, w, h) of the scaled image, which must lie inside it. Only the crop is kept in
    /// memory as pixels.
    pub fn decode_file_region(
        &self,
        path: &str,
        scaled: (u32, u32),
        crop: (i32, i32, i32, i32),
    ) -> Result<Pixels> {
        let wic = self.wic()?;
        let path = crow_win32::wide(path);
        let (cw, ch) = (crop.2.max(0) as u32, crop.3.max(0) as u32);
        let mut data = vec![0u8; (cw * ch * 4) as usize];
        // SAFETY: the path is NUL-terminated; every WIC object is released on drop; `data`
        // has room for exactly the crop at a stride of `cw * 4`.
        unsafe {
            let decoder = wic.CreateDecoderFromFilename(
                PCWSTR(path.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            let scaler = wic.CreateBitmapScaler()?;
            scaler.Initialize(&frame, scaled.0, scaled.1, WICBitmapInterpolationModeFant)?;
            let converter = wic.CreateFormatConverter()?;
            converter.Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            let rc = WICRect {
                X: crop.0,
                Y: crop.1,
                Width: crop.2,
                Height: crop.3,
            };
            converter.CopyPixels(&rc, cw * 4, &mut data)?;
        }
        Ok(Pixels {
            width: cw,
            height: ch,
            data,
        })
    }

    /// What `f` draws on a transparent `width` x `height` pixel canvas at `dpi`. Drawn on
    /// this thread's software device, which its windows draw with anyway; only what is larger
    /// than any display by Direct2D's own, which needs no copy of it.
    pub fn pixels(
        &self,
        width: u32,
        height: u32,
        dpi: u32,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Pixels> {
        if width > 4096 || height > 4096 {
            return self.pixels_of_wic(width, height, dpi, f);
        }
        let mut t = Target::texture(self, (width, height), dpi)?;
        t.frame(None, None, |c| {
            c.clear(Color::TRANSPARENT);
            f(c);
        })?;
        Ok(Pixels {
            width,
            height,
            data: t.pixels()?,
        })
    }

    fn pixels_of_wic(
        &self,
        width: u32,
        height: u32,
        dpi: u32,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Pixels> {
        let wic = self.wic()?;
        let mut data = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: all objects are released on drop; property structs outlive their calls;
        // BeginDraw/EndDraw are paired because `f` cannot unwind; `data` has room for all of
        // the rows of `width * 4` bytes.
        unsafe {
            let bitmap = wic.CreateBitmap(
                width,
                height,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: premultiplied_bgra(),
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bitmap, &props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?;
            let size = (
                crow_win32::dpi::to_dips(width as i32, dpi),
                crow_win32::dpi::to_dips(height as i32, dpi),
            );
            let mut canvas = Canvas::new(&rt, &brush, next_target_id(), size);
            rt.BeginDraw();
            canvas.clear(Color::TRANSPARENT);
            f(&mut canvas);
            rt.EndDraw(None, None)?;
            bitmap.CopyPixels(core::ptr::null(), width * 4, &mut data)?;
        }
        Ok(Pixels {
            width,
            height,
            data,
        })
    }

    /// Renders `f` offscreen into a `width` x `height` pixel canvas at `dpi` and writes a PNG.
    /// Uses the same [`Canvas`] as windows, so a snapshot shows exactly what a window would
    /// draw (minus anything the compositor adds).
    pub fn snapshot(
        &self,
        width: u32,
        height: u32,
        dpi: u32,
        path: &str,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<()> {
        self.save(&self.pixels(width, height, dpi, f)?, path)
    }

    /// Writes a picture to a file: a JPEG if its name ends so, else a PNG.
    pub fn save(&self, p: &Pixels, path: &str) -> Result<()> {
        // SAFETY: the pixels and their length travel together; WIC copies them.
        unsafe {
            let bitmap = self.wic()?.CreateBitmapFromMemory(
                p.width,
                p.height,
                &GUID_WICPixelFormat32bppPBGRA,
                p.width * 4,
                &p.data,
            )?;
            self.write(&bitmap, (p.width, p.height), path)
        }
    }

    /// # Safety
    /// `bitmap` must be a live bitmap of that size.
    unsafe fn write(
        &self,
        bitmap: &IWICBitmapSource,
        (width, height): (u32, u32),
        path: &str,
    ) -> Result<()> {
        let wic = self.wic()?;
        let jpeg = path.to_lowercase().ends_with(".jpg");
        let kind = match jpeg {
            true => &GUID_ContainerFormatJpeg,
            false => &GUID_ContainerFormatPng,
        };
        // SAFETY: all objects are released on drop; the bitmap has the size given.
        unsafe {
            let path = crow_win32::wide(path);
            let stream = wic.CreateStream()?;
            stream.InitializeFromFilename(PCWSTR(path.as_ptr()), GENERIC_WRITE.0)?;
            let encoder = wic.CreateEncoder(kind, core::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            encoder.CreateNewFrame(&mut frame, core::ptr::null_mut())?;
            let frame = frame.ok_or_else(crow_win32::Error::empty)?;
            frame.Initialize(None)?;
            frame.SetSize(width, height)?;
            let mut format = match jpeg {
                true => GUID_WICPixelFormat24bppBGR, // the only kind JPEG has
                false => GUID_WICPixelFormat32bppPBGRA,
            };
            frame.SetPixelFormat(&mut format)?;
            match jpeg {
                true => {
                    let flat = WICConvertBitmapSource(&GUID_WICPixelFormat24bppBGR, bitmap)?;
                    frame.WriteSource(&flat, core::ptr::null())?;
                }
                false => frame.WriteSource(bitmap, core::ptr::null())?,
            }
            frame.Commit()?;
            encoder.Commit()?;
        }
        Ok(())
    }

    /// Converts any WIC source into a cached premultiplied BGRA bitmap.
    ///
    /// # Safety
    /// `source` must be a live WIC bitmap source.
    unsafe fn to_pbgra_bitmap(&self, source: &IWICBitmapSource) -> Result<IWICBitmap> {
        let wic = self.wic()?;
        // SAFETY: per the contract, `source` is live; objects are released on drop.
        unsafe {
            let converter = wic.CreateFormatConverter()?;
            converter.Initialize(
                source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            wic.CreateBitmapFromSource(&converter, WICBitmapCacheOnLoad)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Align, Rect, WEIGHT_NORMAL};

    /// What the device draws, in many pieces, is what Direct2D's own target draws.
    #[test]
    fn pixels_are_the_same_on_both() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let style = r
            .text_style("Segoe UI", 13.0, WEIGHT_NORMAL, Align::Leading)
            .unwrap();
        let text: Vec<u16> = "The quick brown fox".encode_utf16().collect();
        let draw = |c: &mut Canvas<'_>| {
            for i in 0..120 {
                let (x, y) = ((i % 6) as f32 * 60.0, (i / 6) as f32 * 14.5);
                let at = Rect::new(x, y, 57.0, 13.0);
                c.fill_round_rect(at, 5.0, Color::rgba(i as u8 * 2, 90, 200, 0.4));
                c.clip(at, |c| {
                    c.text(&text, &style, at, Color::rgba(255, 255, 255, 0.9))
                });
                c.fill_ellipse(x, y, 6.0, 4.0, Color::rgba(255, 60, 0, 0.5));
            }
        };
        let a = r.pixels(400, 300, 96, draw).unwrap();
        let b = r.pixels_of_wic(400, 300, 96, draw).unwrap();
        let far = a
            .data
            .iter()
            .zip(&b.data)
            .map(|(x, y)| x.abs_diff(*y))
            .max();
        assert!(far <= Some(1), "{far:?}");
        assert!(a.data.iter().any(|v| *v > 200));
    }
}
