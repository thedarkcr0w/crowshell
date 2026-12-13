//! Pictures that are drawn into (Paint), drawn once to be shown often (cards), resized and
//! written to files.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/direct2d/supported-pixel-formats-and-alpha-modes>
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-bitmapsources-howto-modifypixels>
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-creating-encoder>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/combaseapi/nf-combaseapi-createstreamonhglobal>

use core::cell::{Cell, RefCell};

use crow_win32::PxRect;
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_U, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_PROPERTIES, D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_CUSTOM, D2D1_DASH_STYLE_SOLID, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_LINE_JOIN_MITER,
    D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1Bitmap,
    ID2D1DeviceContext, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PIXEL_GEOMETRY_BGR, DWRITE_PIXEL_GEOMETRY_RGB, DWRITE_RENDERING_MODE_DEFAULT,
    IDWriteRenderingParams,
};
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatBmp, GUID_ContainerFormatGif, GUID_ContainerFormatJpeg,
    GUID_ContainerFormatPng, GUID_ContainerFormatTiff, GUID_WICPixelFormat8bppIndexed,
    GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA,
    IWICBitmap, IWICBitmapFrameEncode, IWICBitmapSource, WICBitmapCacheOnLoad,
    WICBitmapDitherTypeErrorDiffusion, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapInterpolationModeFant, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapInterpolationModeNearestNeighbor, WICBitmapLockRead, WICBitmapLockWrite,
    WICBitmapPaletteTypeCustom, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
    WICRect,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
use windows::core::{Interface, PCWSTR};

use crate::image::Image;
use crate::target::Target;
use crate::{Canvas, Color, Pixels, Rect, Renderer, Result, next_target_id, premultiplied_bgra};

/// A picture that can be drawn into with a [`Canvas`] (one DIP a pixel), read and written, and
/// is cheap to show again after a part of it changed.
pub struct Raster {
    wic: IWICBitmap,
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    id: u64,
    width: u32,
    height: u32,
    /// What changed since it was last shown.
    dirty: Cell<Option<PxRect>>,
    /// Goes up with every change.
    changes: Cell<u64>,
    shown: RefCell<Option<(u64, ID2D1Bitmap)>>,
}

/// How text is smoothed in [`Renderer::text_sample`].
#[derive(Clone, Copy, Debug)]
pub struct TextLook {
    /// With the colored parts of each dot.
    pub cleartype: bool,
    /// They are blue, green, red instead of the other way round.
    pub bgr: bool,
    /// 1 (darker) to 2.2 (lighter).
    pub gamma: f32,
    /// 0 to 1: how much stronger thin strokes get.
    pub contrast: f32,
}

fn join(a: PxRect, b: PxRect) -> PxRect {
    PxRect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

impl Renderer {
    /// A transparent picture.
    pub fn raster(&self, width: u32, height: u32) -> Result<Raster> {
        let (width, height) = (width.max(1), height.max(1));
        let wic = self.wic()?;
        // SAFETY: all objects are released on drop; the property struct outlives its call.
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
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bitmap, &props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&Color::TRANSPARENT.d2d(), None)?;
            Ok(Raster {
                wic: bitmap,
                rt,
                brush,
                id: next_target_id(),
                width,
                height,
                dirty: Cell::new(None),
                changes: Cell::new(0),
                shown: RefCell::new(None),
            })
        }
    }

    pub fn raster_from(&self, p: &Pixels) -> Result<Raster> {
        let mut r = self.raster(p.width, p.height)?;
        r.write(r.area(), &p.data);
        Ok(r)
    }

    /// Draws something of `w` by `h` DIPs once, at `scale` pixels a DIP, to be shown often.
    pub fn picture(
        &self,
        w: f32,
        h: f32,
        scale: f32,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Image> {
        self.drawn_once((w, h), scale, Color::TRANSPARENT, None, f)
    }

    /// Drawn on this thread's software device, which a program's windows have anyway. (A
    /// target of Direct2D's own makes another, with a thread for every processor, and keeps
    /// it: 6 MB.)
    fn drawn_once(
        &self,
        (w, h): (f32, f32),
        scale: f32,
        back: Color,
        text: Option<(D2D1_TEXT_ANTIALIAS_MODE, &IDWriteRenderingParams)>,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Image> {
        let px = |v: f32| ((v * scale).ceil() as u32).max(1);
        let (width, height) = (px(w), px(h));
        let dpi = 96.0 * scale;
        let mut t = Target::texture(self, (width, height), dpi.round() as u32)?;
        if let Some((mode, params)) = text {
            t.smooth_text(mode, params);
        }
        t.frame(Some((w, h)), None, |c| {
            c.clear(back);
            f(c);
        })?;
        let data = t.pixels()?;
        let p = Pixels {
            width,
            height,
            data,
        };
        self.image_from_pixels(&p, dpi)
    }

    /// As [`Renderer::picture`], on a plain color, with text smoothed as `look` says: to show
    /// what a choice would look like.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/dwrite/nf-dwrite-idwritefactory-createcustomrenderingparams>
    pub fn text_sample(
        &self,
        size: (f32, f32),
        scale: f32,
        back: Color,
        look: TextLook,
        f: impl FnOnce(&mut Canvas<'_>),
    ) -> Result<Image> {
        let (mode, level) = match look.cleartype {
            true => (D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, 1.0),
            false => (D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, 0.0),
        };
        let order = match look.bgr {
            true => DWRITE_PIXEL_GEOMETRY_BGR,
            false => DWRITE_PIXEL_GEOMETRY_RGB,
        };
        // SAFETY: a live factory and plain values.
        let params = unsafe {
            self.dwrite.CreateCustomRenderingParams(
                look.gamma,
                look.contrast,
                level,
                order,
                DWRITE_RENDERING_MODE_DEFAULT,
            )?
        };
        self.drawn_once(size, scale, back, Some((mode, &params)), f)
    }

    /// The picture in another size; `smooth` blends, otherwise pixels stay squares.
    pub fn resized(&self, p: &Pixels, w: u32, h: u32, smooth: bool) -> Result<Pixels> {
        let wic = self.wic()?;
        let (w, h) = (w.max(1), h.max(1));
        let mut data = vec![0u8; w as usize * h as usize * 4];
        // SAFETY: the source buffer is `height` rows of `width * 4` bytes, as `Pixels` says
        // (the binding passes its length, which WIC checks); `data` has room for the result.
        unsafe {
            let src = wic.CreateBitmapFromMemory(
                p.width,
                p.height,
                &GUID_WICPixelFormat32bppPBGRA,
                p.width * 4,
                &p.data,
            )?;
            let scaler = wic.CreateBitmapScaler()?;
            let mode = if smooth {
                WICBitmapInterpolationModeHighQualityCubic
            } else {
                WICBitmapInterpolationModeNearestNeighbor
            };
            scaler.Initialize(&src, w, h, mode)?;
            scaler.CopyPixels(core::ptr::null(), w * 4, &mut data)?;
        }
        Ok(Pixels {
            width: w,
            height: h,
            data,
        })
    }

    /// The picture in a `CF_DIB` (clipboard) block, as large as it is (see
    /// [`Renderer::decode_dib_within`] for what is refused).
    pub fn decode_dib(&self, dib: &[u8]) -> Result<Pixels> {
        self.decode_dib_within(dib, u32::MAX)
    }

    /// The picture in a `CF_DIB` block, made smaller where it is more than `most` pixels
    /// either way. One that says it has more than [`MOST_DIB_PIXELS`] is refused (the error
    /// says "too large" and its size) when it is to be made smaller, or when it has less than a
    /// byte for each pixel: run-length coded, or cut short, a few bytes say a picture of
    /// gigabytes, which WIC's decoder makes whole first. Any program can put one on the
    /// clipboard.
    pub fn decode_dib_within(&self, dib: &[u8], most: u32) -> Result<Pixels> {
        let wic = self.wic()?;
        let file = bmp_file(dib).ok_or_else(crow_win32::Error::empty)?;
        // SAFETY: `file` outlives the stream, which is released at the end of this block; all
        // objects are released on drop; `data` has room for the picture.
        unsafe {
            let stream = wic.CreateStream()?;
            stream.InitializeFromMemory(&file)?;
            let decoder = wic.CreateDecoderFromStream(
                &stream,
                core::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            let fit = crate::fit_within((w, h), (most, most));
            let pixels = u64::from(w) * u64::from(h);
            if pixels > MOST_DIB_PIXELS && (fit != (w, h) || (dib.len() as u64) < pixels) {
                return Err(too_large(w, h));
            }
            let source: IWICBitmapSource = match fit {
                fit if fit == (w, h) => frame.cast()?,
                (fw, fh) => {
                    let scaler = wic.CreateBitmapScaler()?;
                    scaler.Initialize(&frame, fw, fh, WICBitmapInterpolationModeFant)?;
                    (w, h) = (fw, fh);
                    scaler.cast()?
                }
            };
            let c = wic.CreateFormatConverter()?;
            c.Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            let mut data = vec![0u8; w as usize * h as usize * 4];
            c.CopyPixels(core::ptr::null(), w * 4, &mut data)?;
            Ok(Pixels {
                width: w,
                height: h,
                data,
            })
        }
    }

    /// Writes a picture as PNG, JPEG, BMP, TIFF or GIF (256 colors), going by the file's name.
    /// Only PNG and TIFF keep what is see-through; elsewhere it becomes white. The file is
    /// there whole or not at all.
    pub fn save_picture(&self, path: &std::path::Path, p: &Pixels) -> Result<()> {
        let wic = self.wic()?;
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        // Beside it, by a name of its own: a file of the user's called so is not written over.
        let tmp = crow_win32::saving::spare(path).ok_or_else(crow_win32::Error::empty)?;
        // What could not be written whole goes again, and the file there stays as it was.
        let write = || -> Result<()> {
            let name = crow_win32::wide(&tmp.to_string_lossy());
            // SAFETY: the name outlives the call; the stream is released when this ends,
            // before the file is renamed.
            let stream = unsafe {
                let stream = wic.CreateStream()?;
                stream.InitializeFromFilename(PCWSTR(name.as_ptr()), GENERIC_WRITE.0)?;
                stream.cast::<IStream>()?
            };
            self.encode_into(&stream, &ext, p)
        };
        // When the disk has it all, keeping what Windows knows of the file that was there.
        let done = write().and_then(|()| Ok(crow_win32::saving::put(&tmp, path)?));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    }

    /// A picture as the bytes of a file of a kind (`png`, `jpg` ...: as [`Self::save_picture`]
    /// goes by the name), in memory.
    pub fn encode_picture(&self, p: &Pixels, kind: &str) -> Result<Vec<u8>> {
        // SAFETY: a stream of its own in memory, freed with it; `stat` outlives its call and
        // `data` has room for all that is read into it.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            self.encode_into(&stream, &kind.to_lowercase(), p)?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let n = u32::try_from(stat.cbSize).map_err(|_| crow_win32::Error::empty())?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut data = vec![0u8; n as usize];
            let mut read = 0;
            stream
                .Read(data.as_mut_ptr().cast(), n, Some(&mut read))
                .ok()?;
            data.truncate(read as usize);
            Ok(data)
        }
    }

    fn encode_into(&self, stream: &IStream, ext: &str, p: &Pixels) -> Result<()> {
        let wic = self.wic()?;
        let (container, mut format) = match ext {
            "jpg" | "jpeg" | "jpe" | "jfif" => {
                (GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR)
            }
            "bmp" | "dib" => (GUID_ContainerFormatBmp, GUID_WICPixelFormat24bppBGR),
            "tif" | "tiff" => (GUID_ContainerFormatTiff, GUID_WICPixelFormat32bppBGRA),
            "gif" => (GUID_ContainerFormatGif, GUID_WICPixelFormat8bppIndexed),
            _ => (GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA),
        };
        let opaque;
        let data = if [GUID_ContainerFormatPng, GUID_ContainerFormatTiff].contains(&container) {
            &p.data
        } else {
            opaque = on_white(&p.data);
            &opaque
        };
        // SAFETY: the source buffer is as `Pixels` says; strings and structs outlive their
        // calls; all objects are released when this ends.
        unsafe {
            let src = wic.CreateBitmapFromMemory(
                p.width,
                p.height,
                &GUID_WICPixelFormat32bppPBGRA,
                p.width * 4,
                data,
            )?;
            let encoder = wic.CreateEncoder(&container, core::ptr::null())?;
            encoder.Initialize(stream, WICBitmapEncoderNoCache)?;
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            encoder.CreateNewFrame(&mut frame, core::ptr::null_mut())?;
            let frame = frame.ok_or_else(crow_win32::Error::empty)?;
            frame.Initialize(None)?;
            frame.SetSize(p.width, p.height)?;
            frame.SetPixelFormat(&mut format)?;
            let c = wic.CreateFormatConverter()?;
            let mut dither = WICBitmapDitherTypeNone;
            let (mut palette, mut kind) = (None, WICBitmapPaletteTypeMedianCut);
            if container == GUID_ContainerFormatGif {
                let p = wic.CreatePalette()?;
                p.InitializeFromBitmap(&src, 256, false)?;
                frame.SetPalette(&p)?;
                dither = WICBitmapDitherTypeErrorDiffusion;
                (palette, kind) = (Some(p), WICBitmapPaletteTypeCustom);
            }
            c.Initialize(&src, &format, dither, palette.as_ref(), 0.0, kind)?;
            let source: IWICBitmapSource = c.cast()?;
            frame.WriteSource(&source, core::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
        }
        Ok(())
    }
}

/// Premultiplied pixels over white.
pub fn on_white(data: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    for p in v.as_chunks_mut::<4>().0 {
        let rest = 255 - p[3];
        for c in p.iter_mut().take(3) {
            *c = c.saturating_add(rest);
        }
        p[3] = 255;
    }
    v
}

/// The most pixels a DIB may say it has when it is made smaller as it is read, or when it has
/// fewer bytes than pixels (8192 square).
pub const MOST_DIB_PIXELS: u64 = 8192 * 8192;

/// What says a picture is refused for its size.
fn too_large(w: u32, h: u32) -> crow_win32::Error {
    let text = format!("the picture is too large ({w} \u{d7} {h} pixels)");
    crow_win32::Error::new(windows::Win32::Foundation::E_OUTOFMEMORY, text)
}

/// A bitmap file around a `CF_DIB` block.
fn bmp_file(dib: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = word(0)?;
    let bits = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?);
    let (compression, colors) = (word(16)?, word(32)?);
    // Three masks follow a plain header that says so; then the palette.
    let masks = if compression == 3 && header == 40 {
        12
    } else {
        0
    };
    let palette = match colors {
        0 if bits <= 8 => 4 << bits,
        n => 4 * n.min(256),
    };
    let start = 14 + header.checked_add(masks)?.checked_add(palette)?;
    let mut f = Vec::with_capacity(14 + dib.len());
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&(14 + dib.len() as u32).to_le_bytes());
    f.extend_from_slice(&[0; 4]);
    f.extend_from_slice(&start.to_le_bytes());
    f.extend_from_slice(dib);
    Some(f)
}

impl Raster {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn area(&self) -> PxRect {
        PxRect {
            left: 0,
            top: 0,
            right: self.width as i32,
            bottom: self.height as i32,
        }
    }

    /// The part of a rectangle that is in the picture.
    pub fn within(&self, r: PxRect) -> PxRect {
        let a = self.area();
        let left = r.left.clamp(0, a.right);
        let top = r.top.clamp(0, a.bottom);
        PxRect {
            left,
            top,
            right: r.right.clamp(left, a.right),
            bottom: r.bottom.clamp(top, a.bottom),
        }
    }

    fn touch(&self, r: PxRect) {
        let r = self.within(r);
        if r.width() > 0 && r.height() > 0 {
            self.changes.set(self.changes.get() + 1);
            let d = self.dirty.get();
            self.dirty.set(Some(d.map_or(r, |d| join(d, r))));
        }
    }

    /// Draws into it. `touched` is what may change.
    pub fn draw(&mut self, touched: PxRect, f: impl FnOnce(&mut Canvas<'_>)) {
        let size = (self.width as f32, self.height as f32);
        let mut canvas = Canvas::new(&self.rt, &self.brush, self.id, size);
        // SAFETY: live target; BeginDraw/EndDraw are paired because `f` cannot unwind.
        unsafe {
            self.rt.BeginDraw();
            f(&mut canvas);
            let _ = self.rt.EndDraw(None, None);
        }
        self.touch(touched);
    }

    /// Tells one state of it from another.
    pub fn changes(&self) -> u64 {
        self.changes.get()
    }

    /// A smaller one of it, `w` by `h` pixels, every pixel of which counts.
    pub fn smaller(&self, r: &Renderer, w: u32, h: u32, dpi: f32) -> Result<Image> {
        let wic = r.wic()?;
        // SAFETY: live WIC objects, released on drop; nothing draws into the bitmap now.
        unsafe {
            let scaler = wic.CreateBitmapScaler()?;
            let mode = WICBitmapInterpolationModeFant;
            scaler.Initialize(&self.wic, w.max(1), h.max(1), mode)?;
            let copy = wic.CreateBitmapFromSource(&scaler, WICBitmapCacheOnLoad)?;
            Ok(Image::new(copy, dpi))
        }
    }

    /// Lets go of its copy for the window it was shown in ([`crate::Surface::release`]).
    pub fn release(&self) {
        *self.shown.borrow_mut() = None;
    }

    /// The pixels of a part.
    pub fn read(&self, r: PxRect) -> Pixels {
        let r = self.within(r);
        let (w, h) = (r.width(), r.height());
        let mut data = vec![0u8; (w * h * 4) as usize];
        if w > 0 && h > 0 {
            let rc = WICRect {
                X: r.left,
                Y: r.top,
                Width: w,
                Height: h,
            };
            // SAFETY: the rectangle is inside the bitmap; `data` holds exactly its pixels at
            // a stride of `w * 4`.
            let _ = unsafe { self.wic.CopyPixels(&rc, w as u32 * 4, &mut data) };
        }
        Pixels {
            width: w as u32,
            height: h as u32,
            data,
        }
    }

    /// Lends the pixels of a part, row by row, to look at or change.
    pub fn rows(&mut self, r: PxRect, mut f: impl FnMut(usize, &mut [u8])) {
        let r = self.within(r);
        if r.width() <= 0 || r.height() <= 0 {
            return;
        }
        let rc = WICRect {
            X: r.left,
            Y: r.top,
            Width: r.width(),
            Height: r.height(),
        };
        let flags = (WICBitmapLockRead.0 | WICBitmapLockWrite.0) as u32;
        // SAFETY: nothing draws while the lock is held (`&mut self`); each row slice lies
        // within the locked block, whose size and stride WIC reports; the lock is released
        // when it goes out of scope.
        unsafe {
            let Ok(lock) = self.wic.Lock(&rc, flags) else {
                return;
            };
            let (mut size, mut data) = (0, core::ptr::null_mut());
            let Ok(stride) = lock.GetStride() else { return };
            if lock.GetDataPointer(&mut size, &mut data).is_err() || data.is_null() {
                return;
            }
            let row = r.width() as usize * 4;
            for y in 0..r.height() as usize {
                let at = y * stride as usize;
                if at + row > size as usize {
                    break;
                }
                f(y, core::slice::from_raw_parts_mut(data.add(at), row));
            }
        }
        self.touch(r);
    }

    /// Puts pixels where they came from (rows of the rectangle's width).
    pub fn write(&mut self, r: PxRect, data: &[u8]) {
        let r = self.within(r);
        let row = r.width() as usize * 4;
        if row == 0 || data.len() < row * r.height() as usize {
            return;
        }
        self.rows(r, |y, out| {
            out.copy_from_slice(&data[y * row..(y + 1) * row])
        });
    }
}

/// How a line is drawn ([`Canvas::stroke`]).
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Pen {
    pub width: f32,
    /// Round ends and corners; otherwise they are sharp.
    pub round: bool,
    /// The last point is joined to the first.
    pub closed: bool,
    /// Lengths of a dash and of the gap after it.
    pub dash: Option<(f32, f32)>,
}

impl Canvas<'_> {
    /// Shows a picture in `dst` (DIPs), with its pixels as squares, or blended. Made much
    /// smaller it flickers; [`Raster::smaller`] does not, and takes time.
    pub fn raster(&mut self, img: &Raster, dst: Rect, squares: bool) {
        self.queue(16);
        let Some(b) = self.upload(img) else { return };
        let mode = if squares {
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else {
            D2D1_INTERPOLATION_MODE_LINEAR
        };
        // SAFETY: between BeginDraw and EndDraw on the target that owns the bitmap; the
        // rectangle outlives the call.
        unsafe {
            if let Ok(dc) = self.rt.cast::<ID2D1DeviceContext>() {
                dc.DrawBitmap(&b, Some(&dst.d2d()), 1.0, mode, None, None);
            }
        }
    }

    /// The picture on this canvas' target, brought up to date where it changed.
    fn upload(&self, img: &Raster) -> Option<ID2D1Bitmap> {
        let mut shown = img.shown.borrow_mut();
        let old = shown
            .as_ref()
            .filter(|(id, _)| *id == self.target_id)
            .map(|(_, b)| b.clone());
        let (bitmap, part) = match old {
            Some(b) => match img.dirty.take() {
                Some(r) => (b, r),
                None => return Some(b),
            },
            None => {
                img.dirty.set(None);
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: premultiplied_bgra(),
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                let size = D2D_SIZE_U {
                    width: img.width,
                    height: img.height,
                };
                // SAFETY: live target; no initial data; `props` outlives the call.
                let b = unsafe { self.rt.CreateBitmap(size, None, 0, &props) }.ok()?;
                *shown = Some((self.target_id, b.clone()));
                (b, img.area())
            }
        };
        let rc = WICRect {
            X: part.left,
            Y: part.top,
            Width: part.width(),
            Height: part.height(),
        };
        let to = D2D_RECT_U {
            left: part.left as u32,
            top: part.top as u32,
            right: part.right as u32,
            bottom: part.bottom as u32,
        };
        // SAFETY: the rectangle is inside both bitmaps; the locked rows stay valid until the
        // lock is released at the end of the block, after they were copied.
        unsafe {
            let lock = img.wic.Lock(&rc, WICBitmapLockRead.0 as u32).ok()?;
            let (mut size, mut data) = (0, core::ptr::null_mut());
            let stride = lock.GetStride().ok()?;
            lock.GetDataPointer(&mut size, &mut data).ok()?;
            bitmap
                .CopyFromMemory(Some(&to), data as *const core::ffi::c_void, stride)
                .ok()?;
        }
        Some(bitmap)
    }

    /// Edges as whole pixels from now on, or smooth again.
    pub fn jagged(&mut self, on: bool) {
        use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;
        // SAFETY: a plain call on a live target.
        unsafe {
            self.rt.SetAntialiasMode(if on {
                D2D1_ANTIALIAS_MODE_ALIASED
            } else {
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE
            })
        };
    }

    /// Draws a line through `points`.
    pub fn stroke(&mut self, points: &[(f32, f32)], c: Color, pen: Pen) {
        let Some(g) = self.path(points, pen.closed) else {
            return;
        };
        let cap = if pen.round {
            D2D1_CAP_STYLE_ROUND
        } else {
            D2D1_CAP_STYLE_FLAT
        };
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: cap,
            endCap: cap,
            dashCap: D2D1_CAP_STYLE_FLAT,
            lineJoin: if pen.round {
                D2D1_LINE_JOIN_ROUND
            } else {
                D2D1_LINE_JOIN_MITER
            },
            miterLimit: 10.0,
            dashStyle: if pen.dash.is_some() {
                D2D1_DASH_STYLE_CUSTOM
            } else {
                D2D1_DASH_STYLE_SOLID
            },
            dashOffset: 0.0,
        };
        // Direct2D counts dashes in widths of the line.
        let w = pen.width.max(0.01);
        let dash = pen.dash.map(|(a, b)| [a / w, b / w]);
        let b = self.brush(c);
        // SAFETY: between BeginDraw and EndDraw on a live target; the property struct and
        // the dashes outlive the calls.
        unsafe {
            let Ok(f) = self.rt.GetFactory() else { return };
            let f: ID2D1Factory = f;
            let style = f
                .CreateStrokeStyle(&props, dash.as_ref().map(|d| d.as_slice()))
                .ok();
            self.rt.DrawGeometry(&g, b, pen.width, style.as_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Color = Color::rgba(255, 0, 0, 1.0);

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> PxRect {
        PxRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn drawn_read_and_written() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut p = r.raster(4, 3).unwrap();
        p.draw(rect(0, 0, 4, 3), |c| {
            c.clear(Color::rgba(255, 255, 255, 1.0));
            c.fill_rect(Rect::new(1.0, 1.0, 2.0, 1.0), RED);
        });
        let px = p.read(rect(0, 1, 4, 2));
        assert_eq!((px.width, px.height), (4, 1));
        assert_eq!(&px.data[..8], &[255, 255, 255, 255, 0, 0, 255, 255]);
        p.write(rect(0, 0, 1, 1), &[1, 2, 3, 255]);
        assert_eq!(p.read(rect(-5, -5, 1, 1)).data, [1, 2, 3, 255]);
        // Written and read again.
        let path = std::env::temp_dir().join(format!("crow-raster-{}.png", std::process::id()));
        let all = p.read(p.area());
        r.save_picture(&path, &all).unwrap();
        let back = r
            .decode_photo(&path.to_string_lossy(), (100, 100), 0)
            .unwrap();
        assert_eq!(back.pixels.data, all.data);
        let jpg = path.with_extension("jpg");
        r.save_picture(&jpg, &all).unwrap();
        assert_eq!(r.file_image_size(&jpg.to_string_lossy()).unwrap(), (4, 3));
        let (tif, gif) = (path.with_extension("tif"), path.with_extension("gif"));
        for f in [&tif, &gif] {
            r.save_picture(f, &all).unwrap();
            let back = r.decode_photo(&f.to_string_lossy(), (100, 100), 0).unwrap();
            assert_eq!(back.pixels.data, all.data, "{}", f.display());
        }
        // Over a picture of the user's: a file of theirs by the name it used to be written by
        // first stays, and so does when the picture was made.
        let theirs = path.with_extension("png.new");
        std::fs::write(&theirs, b"the user's").unwrap();
        let made = std::fs::metadata(&path).unwrap().created().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        r.save_picture(&path, &all).unwrap();
        assert_eq!(std::fs::read(&theirs).unwrap(), b"the user's");
        assert_eq!(std::fs::metadata(&path).unwrap().created().unwrap(), made);
        for f in [path.clone(), jpg, tif, gif, theirs] {
            let _ = std::fs::remove_file(f);
        }
        // What JPEG can't hold is not saved, and leaves nothing behind.
        let wide = crate::Pixels {
            width: 70_000,
            height: 1,
            data: vec![255; 280_000],
        };
        let jpg = path.with_extension("wide.jpg");
        assert!(r.save_picture(&jpg, &wide).is_err());
        assert!(!jpg.exists());
        let beside = |e: std::fs::DirEntry| {
            let name = jpg.file_name().unwrap().to_string_lossy().into_owned();
            e.file_name().to_string_lossy().starts_with(&name)
        };
        let dir = std::fs::read_dir(std::env::temp_dir()).unwrap();
        assert!(!dir.flatten().any(beside));
        let big = r.resized(&all, 8, 6, false).unwrap();
        assert_eq!((big.width, big.height, big.data.len()), (8, 6, 192));
        assert_eq!(&big.data[..4], &[1, 2, 3, 255]);
    }

    /// A picture as a file's bytes, without a file.
    #[test]
    fn written_in_memory() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let p = Pixels {
            width: 3,
            height: 2,
            data: [10, 20, 30, 255].repeat(6),
        };
        let png = r.encode_picture(&p, "png").unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(r.decode_bytes(&png, 100).unwrap().data, p.data);
        let jpg = r.encode_picture(&p, "JPG").unwrap();
        assert!(jpg.starts_with(&[0xFF, 0xD8]));
        assert_eq!(r.decode_bytes(&jpg, 100).unwrap().width, 3);
    }

    #[test]
    fn clipboard_pictures() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let p = crow_win32::shell::Bgra {
            width: 2,
            height: 1,
            data: vec![10, 20, 30, 255, 40, 50, 60, 255],
        };
        let d = r.decode_dib(&crow_win32::capture::to_dib(&p)).unwrap();
        assert_eq!((d.width, d.height, d.data), (2, 1, p.data));
        assert!(r.decode_dib(&[1, 2, 3]).is_err());
    }

    /// A header that says a picture of 20,000 square, run-length coded in a few bytes, as any
    /// program may put on the clipboard: refused at once, however large it may be shown.
    #[test]
    fn a_clipboard_picture_that_says_gigabytes_is_refused() {
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let dib = |w: u32, h: u32, compression: u32| {
            let mut d = Vec::new();
            for n in [40, w, h, 1 | 8 << 16, compression, 0, 0, 0, 2, 0] {
                d.extend(u32::to_le_bytes(n));
            }
            d.extend([0, 0, 0, 0, 255, 255, 255, 0]); // black, white
            d.extend([0, 1]); // the end of the picture
            d
        };
        let bomb = dib(20_000, 20_000, 1);
        let started = std::time::Instant::now();
        for most in [u32::MAX, 16_384, 1024] {
            let e = r.decode_dib_within(&bomb, most).unwrap_err();
            assert!(e.message().contains("too large (20000 \u{d7} 20000"), "{e}");
        }
        assert!(r.decode_dib(&bomb).is_err());
        // Uncompressed and cut short: the same.
        assert!(r.decode_dib(&dib(9000, 9000, 0)).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // A small one in a few bytes is still read, also made smaller.
        let small = r.decode_dib(&dib(300, 200, 1)).unwrap();
        assert_eq!((small.width, small.height), (300, 200));
        let smaller = r.decode_dib_within(&dib(300, 200, 1), 30).unwrap();
        assert_eq!((smaller.width, smaller.height), (30, 20));
    }

    /// Pictures other programs made, damaged: an error at most.
    #[test]
    fn damaged_pictures_do_no_harm() {
        use crate::fuzz::{Rng, rounds};
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let mut dib = Vec::new();
        for n in [40u32, 4, 3, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            dib.extend(n.to_le_bytes());
        }
        dib.extend([7; 48]);
        let dir = std::env::temp_dir().join(format!("crow-odd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = Pixels {
            width: 5,
            height: 4,
            data: [9, 9, 9, 255].repeat(20),
        };
        let mut files = Vec::new();
        for ext in ["png", "jpg", "bmp"] {
            let f = dir.join(format!("whole.{ext}"));
            r.save_picture(&f, &p).unwrap();
            files.push((ext, std::fs::read(f).unwrap()));
        }
        let mut gif = b"GIF89a\x02\0\x02\0\x80\0\0\0\0\0\xFF\xFF\xFF".to_vec();
        for _ in 0..2 {
            gif.extend(b"\x21\xF9\x04\x0C\x05\0\0\0\x2C\0\0\0\0\x02\0\x02\0\0\x02\x02\x84\x51\0");
        }
        gif.push(0x3B);
        files.push(("gif", gif));
        for seed in 0..rounds(60) {
            let mut g = Rng::new(seed);
            let _ = r.decode_dib(&g.damaged(&dib));
            let (ext, b) = g.pick(&files);
            let f = dir.join(format!("x.{ext}"));
            let b = if seed > 3 { g.damaged(b) } else { b.clone() };
            std::fs::write(&f, &b).unwrap();
            let f = f.to_string_lossy();
            let _ = r.decode_photo(&f, (64, 64), 1);
            let _ = r.decode_animation(&f);
            let _ = r.decode_bytes(&b, 64);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
