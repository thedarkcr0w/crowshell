//! Decoding whole pictures for viewing: scaled while decoding, turned the way the camera was
//! held (EXIF orientation), converted to sRGB from the picture's own color profile, and
//! animated GIFs and WebPs composed into full frames. Slow for big files: call it on a worker thread
//! with its own COM apartment and [`Renderer`].
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-lh>
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/photo-metadata-policies>
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-native-image-format-metadata-queries>

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapDecoder,
    IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory, IWICMetadataQueryReader,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeMedianCut, WICColorContextExifColorSpace, WICColorContextProfile,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PropVariantClear, PropVariantToUInt32,
};
use windows::core::{Interface, PCWSTR};

use crate::{Pixels, Renderer, Result};

/// A decoded picture.
pub struct Photo {
    pub pixels: Pixels,
    /// Size of the whole picture as it is shown (after orientation), in pixels.
    pub full: (u32, u32),
}

/// EXIF orientations 1..=8: how the stored picture must be turned to stand upright.
/// <https://learn.microsoft.com/en-us/windows/win32/properties/props-system-photo-orientation>
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Orientation {
    /// Quarter turns clockwise, after mirroring.
    turns: u8,
    /// Mirrored left to right first.
    mirror: bool,
}

impl Orientation {
    pub const UPRIGHT: Self = Self {
        turns: 0,
        mirror: false,
    };

    pub fn from_exif(v: u32) -> Self {
        let (turns, mirror) = match v {
            2 => (0, true),
            3 => (2, false),
            4 => (2, true),
            5 => (3, true),
            6 => (1, false),
            7 => (1, true),
            8 => (3, false),
            _ => (0, false),
        };
        Self { turns, mirror }
    }

    /// Turned by `n` more quarter turns clockwise.
    pub fn turned(self, n: u8) -> Self {
        Self {
            turns: (self.turns + n) % 4,
            ..self
        }
    }

    /// Width and height swap.
    fn sideways(self) -> bool {
        self.turns % 2 == 1
    }

    fn size(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.sideways() { (h, w) } else { (w, h) }
    }

    /// The picture with this orientation applied.
    pub fn apply(self, p: Pixels) -> Pixels {
        if self == Self::UPRIGHT {
            return p;
        }
        let (w, h) = (p.width as usize, p.height as usize);
        let (tw, th) = self.size((p.width, p.height));
        let mut data = vec![0u8; p.data.len()];
        for (ty, row) in data.chunks_exact_mut(tw as usize * 4).enumerate() {
            for (tx, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                // Where this pixel of the result comes from: undo the turn, then the mirror.
                let (x, y) = match self.turns {
                    0 => (tx, ty),
                    1 => (ty, h - 1 - tx),
                    2 => (w - 1 - tx, h - 1 - ty),
                    _ => (w - 1 - ty, tx),
                };
                let x = if self.mirror { w - 1 - x } else { x };
                let s = (y * w + x) * 4;
                px.copy_from_slice(&p.data[s..s + 4]);
            }
        }
        Pixels {
            width: tw,
            height: th,
            data,
        }
    }
}

/// One frame of an animation and how long it shows.
pub struct AnimationFrame {
    pub pixels: Pixels,
    pub ms: u32,
}

/// An animation never takes more memory than this (its frames are kept whole).
const MAX_ANIMATION: u64 = 256 * 1024 * 1024;

/// The largest size with the aspect of `size` that fits in `max`; never larger than `size`.
pub fn fit_within(size: (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let (w, h) = (size.0.max(1) as f64, size.1.max(1) as f64);
    let s = (f64::from(max.0) / w).min(f64::from(max.1) / h).min(1.0);
    (
        ((w * s).round() as u32).max(1),
        ((h * s).round() as u32).max(1),
    )
}

/// A whole number from the picture's metadata.
pub(crate) fn number(q: &IWICMetadataQueryReader, name: &str) -> Option<u32> {
    let name = crow_win32::wide(name);
    let mut v = PROPVARIANT::default();
    // SAFETY: NUL-terminated name; `v` outlives the calls and is cleared once.
    unsafe {
        q.GetMetadataByName(PCWSTR(name.as_ptr()), &mut v).ok()?;
        let n = PropVariantToUInt32(&v).ok();
        let _ = PropVariantClear(&mut v);
        n
    }
}

impl Renderer {
    pub(crate) fn decoder(&self, path: &str) -> Result<IWICBitmapDecoder> {
        let w = crow_win32::wide(path);
        // SAFETY: NUL-terminated path that outlives the call.
        unsafe {
            self.wic()?.CreateDecoderFromFilename(
                PCWSTR(w.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
        }
    }

    /// Decodes a picture no larger than `max` pixels (after orientation), turned upright and
    /// then by `turns` quarter turns clockwise, in sRGB. Multi-size files (icons) give their
    /// largest picture.
    pub fn decode_photo(&self, path: &str, max: (u32, u32), turns: u8) -> Result<Photo> {
        self.decode_page(path, 0, max, turns)
    }

    /// [`Renderer::decode_photo`], of another than the first page of a file with several.
    pub fn decode_page(&self, path: &str, page: u32, max: (u32, u32), turns: u8) -> Result<Photo> {
        let wic = self.wic()?;
        let decoder = self.decoder(path)?;
        let icon = path.to_ascii_lowercase().ends_with(".ico");
        // SAFETY: every WIC object is live and released on drop; out-pointers outlive their
        // calls; the pixel buffer holds exactly `sh` rows of `sw * 4` bytes.
        unsafe {
            let mut frame = decoder.GetFrame(page)?;
            let mut size = frame_size(&frame)?;
            if icon {
                for i in 1..decoder.GetFrameCount()? {
                    let f = decoder.GetFrame(i)?;
                    let s = frame_size(&f)?;
                    if s.0 > size.0 {
                        (frame, size) = (f, s);
                    }
                }
            }
            let exif = frame
                .GetMetadataQueryReader()
                .ok()
                .and_then(|q| number(&q, "System.Photo.Orientation"))
                .unwrap_or(1);
            let turn = Orientation::from_exif(exif).turned(turns);
            let full = turn.size(size);
            let (sw, sh) = turn.size(fit_within(full, max));
            let mut src: IWICBitmapSource = frame.cast()?;
            if (sw, sh) != size {
                let scaler = wic.CreateBitmapScaler()?;
                scaler.Initialize(&src, sw, sh, WICBitmapInterpolationModeHighQualityCubic)?;
                src = scaler.cast()?;
            }
            if let Some(t) = to_srgb(wic, &frame, &src) {
                src = t;
            }
            let pixels = read_pixels(wic, &src, sw, sh)?;
            Ok(Photo {
                pixels: turn.apply(pixels),
                full,
            })
        }
    }

    /// The frames of an animated GIF or WebP, composed, or `None` for a still picture (or an
    /// animation too large to keep in memory).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/wincodec/ne-wincodec-wicwebpanmfproperties>
    pub fn decode_animation(&self, path: &str) -> Result<Option<Vec<AnimationFrame>>> {
        let name = path.to_ascii_lowercase();
        let webp = name.ends_with(".webp");
        if !webp && !name.ends_with(".gif") {
            return Ok(None);
        }
        let wic = self.wic()?;
        let decoder = self.decoder(path)?;
        // SAFETY: live WIC objects; buffers are sized for the frames read into them.
        unsafe {
            let count = decoder.GetFrameCount()?;
            if count < 2 {
                return Ok(None);
            }
            let first = frame_size(&decoder.GetFrame(0)?)?;
            if webp {
                // Its frames are read as they are seen.
                let (w, h) = first;
                if u64::from(w) * u64::from(h) * 4 * u64::from(count) > MAX_ANIMATION {
                    return Ok(None);
                }
                let mut frames = Vec::with_capacity(count as usize);
                for i in 0..count {
                    let f = decoder.GetFrame(i)?;
                    if frame_size(&f)? != first {
                        return Ok(None);
                    }
                    let ms = f.GetMetadataQueryReader().ok();
                    let ms = ms.and_then(|q| number(&q, "/ANMF/FrameDuration"));
                    frames.push(AnimationFrame {
                        pixels: read_pixels(wic, &f.cast()?, w, h)?,
                        ms: ms.filter(|ms| (11..60_000).contains(ms)).unwrap_or(100),
                    });
                }
                return Ok(Some(frames));
            }
            let q = decoder.GetMetadataQueryReader()?;
            let w = number(&q, "/logscrdesc/Width").filter(|&n| n > 0);
            let h = number(&q, "/logscrdesc/Height").filter(|&n| n > 0);
            let (w, h) = (w.unwrap_or(first.0), h.unwrap_or(first.1));
            if u64::from(w) * u64::from(h) * 4 * u64::from(count) > MAX_ANIMATION {
                return Ok(None);
            }
            let mut canvas = vec![0u8; (w * h * 4) as usize];
            let mut frames = Vec::with_capacity(count as usize);
            for i in 0..count {
                let f = decoder.GetFrame(i)?;
                let (fw, fh) = frame_size(&f)?;
                // A broken one says it is larger than there is memory for.
                if u64::from(fw) * u64::from(fh) * 4 > MAX_ANIMATION {
                    return Ok(None);
                }
                let m = f.GetMetadataQueryReader()?;
                let left = number(&m, "/imgdesc/Left").unwrap_or(0);
                let top = number(&m, "/imgdesc/Top").unwrap_or(0);
                let delay = number(&m, "/grctlext/Delay").unwrap_or(0);
                let disposal = number(&m, "/grctlext/Disposal").unwrap_or(0);
                let px = read_pixels(wic, &f.cast()?, fw, fh)?;
                let before = (disposal == 3).then(|| canvas.clone());
                compose(&mut canvas, (w, h), &px, (left, top), false);
                frames.push(AnimationFrame {
                    pixels: Pixels {
                        width: w,
                        height: h,
                        data: canvas.clone(),
                    },
                    // Browsers show "as fast as possible" (0 or 10 ms) as 100 ms.
                    ms: if delay < 2 { 100 } else { delay * 10 },
                });
                match (disposal, before) {
                    (2, _) => compose(&mut canvas, (w, h), &px, (left, top), true),
                    (3, Some(b)) => canvas = b,
                    _ => {}
                }
            }
            Ok(Some(frames))
        }
    }
}

/// Puts the opaque pixels of a GIF frame on the canvas, or clears the area it covers.
pub(crate) fn compose(
    canvas: &mut [u8],
    (w, h): (u32, u32),
    px: &Pixels,
    (left, top): (u32, u32),
    clear: bool,
) {
    for y in 0..px.height.min(h.saturating_sub(top)) {
        for x in 0..px.width.min(w.saturating_sub(left)) {
            let s = ((y * px.width + x) * 4) as usize;
            let d = (((y + top) * w + x + left) * 4) as usize;
            if clear {
                canvas[d..d + 4].fill(0);
            } else if px.data[s + 3] != 0 {
                canvas[d..d + 4].copy_from_slice(&px.data[s..s + 4]);
            }
        }
    }
}

/// # Safety
/// `frame` must be a live WIC frame.
pub(crate) unsafe fn frame_size(frame: &IWICBitmapFrameDecode) -> Result<(u32, u32)> {
    let (mut w, mut h) = (0, 0);
    // SAFETY: per the contract; out-pointers outlive the call.
    unsafe { frame.GetSize(&mut w, &mut h)? };
    Ok((w, h))
}

/// # Safety
/// `src` must be a live WIC source of `w` x `h` pixels.
pub(crate) unsafe fn read_pixels(
    wic: &IWICImagingFactory,
    src: &IWICBitmapSource,
    w: u32,
    h: u32,
) -> Result<Pixels> {
    let mut data = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: per the contract; `data` holds `h` rows of `w * 4` bytes.
    unsafe {
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(
            src,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        let all = WICRect {
            X: 0,
            Y: 0,
            Width: w as i32,
            Height: h as i32,
        };
        conv.CopyPixels(&all, w * 4, &mut data)?;
    }
    Ok(Pixels {
        width: w,
        height: h,
        data,
    })
}

/// `src` converted to sRGB when the picture says it is in another color space (Display P3
/// from phones, Adobe RGB, CMYK). `None` when it is sRGB already, or cannot be converted (it
/// is then shown as it is).
/// <https://learn.microsoft.com/en-us/windows/win32/api/wincodec/nn-wincodec-iwiccolortransform>
///
/// # Safety
/// `frame` and `src` must be live WIC objects.
unsafe fn to_srgb(
    wic: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
    src: &IWICBitmapSource,
) -> Option<IWICBitmapSource> {
    const SRGB: u32 = 1;
    const ADOBE_RGB: u32 = 2;
    // SAFETY: per the contract; contexts are created before the calls that fill them, and
    // the profile buffer is as long as the length passed.
    unsafe {
        let mut count = 0;
        frame.GetColorContexts(&mut [], &mut count).ok()?;
        if count == 0 {
            return None;
        }
        let mut contexts = Vec::with_capacity(count as usize);
        for _ in 0..count {
            contexts.push(Some(wic.CreateColorContext().ok()?));
        }
        frame.GetColorContexts(&mut contexts, &mut count).ok()?;
        let own = contexts.into_iter().flatten().find(|c| {
            let kind = c.GetType().unwrap_or_default();
            if kind == WICColorContextProfile {
                let mut len = 0;
                let _ = c.GetProfileBytes(&mut [], &mut len);
                let mut bytes = vec![0u8; len as usize];
                len > 0 && c.GetProfileBytes(&mut bytes, &mut len).is_ok() && !says_srgb(&bytes)
            } else {
                kind == WICColorContextExifColorSpace && c.GetExifColorSpace() == Ok(ADOBE_RGB)
            }
        })?;
        let srgb = wic.CreateColorContext().ok()?;
        srgb.InitializeFromExifColorSpace(SRGB).ok()?;
        let t = wic.CreateColorTransformer().ok()?;
        t.Initialize(src, &own, &srgb, &GUID_WICPixelFormat32bppBGRA)
            .ok()?;
        t.cast().ok()
    }
}

/// Whether an ICC profile's description names sRGB (as text or UTF-16).
fn says_srgb(profile: &[u8]) -> bool {
    let has = |needle: &[u8]| profile.windows(needle.len()).any(|w| w == needle);
    has(b"sRGB") || has(b"s\0R\0G\0B") || has(b"\0s\0R\0G\0B")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3 x 2 picture whose pixels are numbered 1..=6 in their blue byte.
    fn numbered() -> Pixels {
        Pixels {
            width: 3,
            height: 2,
            data: (1..=6u8).flat_map(|n| [n, 0, 0, 255]).collect(),
        }
    }

    fn blues(p: &Pixels) -> Vec<u8> {
        p.data.as_chunks::<4>().0.iter().map(|c| c[0]).collect()
    }

    #[test]
    fn exif_orientations_stand_the_picture_upright() {
        // Stored:  1 2 3
        //          4 5 6
        // EXIF names where the stored first row and first column belong.
        let shown: [(u32, (u32, u32), [u8; 6]); 8] = [
            (1, (3, 2), [1, 2, 3, 4, 5, 6]),
            (2, (3, 2), [3, 2, 1, 6, 5, 4]), // row top, column right
            (3, (3, 2), [6, 5, 4, 3, 2, 1]), // bottom, right
            (4, (3, 2), [4, 5, 6, 1, 2, 3]), // bottom, left
            (5, (2, 3), [1, 4, 2, 5, 3, 6]), // left, top
            (6, (2, 3), [4, 1, 5, 2, 6, 3]), // right, top
            (7, (2, 3), [6, 3, 5, 2, 4, 1]), // right, bottom
            (8, (2, 3), [3, 6, 2, 5, 1, 4]), // left, bottom
        ];
        for (exif, size, want) in shown {
            let p = Orientation::from_exif(exif).apply(numbered());
            assert_eq!((p.width, p.height), size, "orientation {exif}");
            assert_eq!(blues(&p), want, "orientation {exif}");
        }
    }

    #[test]
    fn turning_four_times_changes_nothing() {
        let mut o = Orientation::UPRIGHT;
        let mut p = numbered();
        for _ in 0..4 {
            p = Orientation::UPRIGHT.turned(1).apply(p);
            o = o.turned(1);
        }
        assert_eq!(blues(&p), [1, 2, 3, 4, 5, 6]);
        assert_eq!(o, Orientation::UPRIGHT);
    }

    #[test]
    fn fits_without_enlarging() {
        assert_eq!(fit_within((4000, 3000), (1000, 1000)), (1000, 750));
        assert_eq!(fit_within((300, 200), (1000, 1000)), (300, 200));
        assert_eq!(fit_within((10_000, 1), (100, 100)), (100, 1));
    }

    #[test]
    fn a_webp_that_moves() {
        // Two frames, 6 x 4: red for 70 ms; a blue dot in it for 130 ms.
        #[rustfmt::skip]
        let webp: &[u8] = &[
            82, 73, 70, 70, 134, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88,
            10, 0, 0, 0, 18, 0, 0, 0, 5, 0, 0, 3, 0, 0, 65, 78,
            73, 77, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 65, 78, 77, 70,
            40, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 3, 0, 0,
            70, 0, 0, 2, 86, 80, 56, 76, 15, 0, 0, 0, 47, 5, 192, 0,
            0, 7, 16, 253, 143, 254, 7, 34, 162, 255, 1, 0, 65, 78, 77, 70,
            42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0,
            130, 0, 0, 0, 86, 80, 56, 76, 17, 0, 0, 0, 47, 1, 64, 0,
            16, 15, 16, 49, 255, 243, 31, 140, 17, 136, 232, 127, 8, 0,
        ];
        let _com = crow_win32::com::init_sta();
        let r = Renderer::new().unwrap();
        let path = std::env::temp_dir().join(format!("crow-anim-{}.webp", std::process::id()));
        std::fs::write(&path, webp).unwrap();
        let name = path.to_string_lossy();
        // Where Windows has the part that reads them (it comes with Windows 11).
        if r.decode_photo(&name, (100, 100), 0).is_ok() {
            let frames = r.decode_animation(&name).unwrap().unwrap();
            let ms: Vec<u32> = frames.iter().map(|f| f.ms).collect();
            assert_eq!(ms, [70, 130]);
            let dot = |f: &AnimationFrame| f.pixels.data[28..32].to_vec();
            assert_eq!(dot(&frames[0]), [0, 0, 255, 255]);
            assert_eq!(dot(&frames[1]), [255, 0, 0, 255]);
            // What did not change is there too.
            assert_eq!(frames[1].pixels.data[..4], [0, 0, 255, 255]);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn gif_frames_keep_what_they_do_not_cover() {
        let mut canvas = vec![9u8; 2 * 2 * 4];
        let px = Pixels {
            width: 2,
            height: 1,
            data: vec![1, 1, 1, 255, 0, 0, 0, 0],
        };
        compose(&mut canvas, (2, 2), &px, (0, 1), false);
        assert_eq!(canvas[8..12], [1, 1, 1, 255]);
        assert_eq!(canvas[12..16], [9, 9, 9, 9]); // transparent: what was there stays
        compose(&mut canvas, (2, 2), &px, (1, 1), true);
        assert_eq!(canvas[12..16], [0, 0, 0, 0]);
    }
}
