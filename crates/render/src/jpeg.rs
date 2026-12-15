//! Pictures as JPEG in memory, at a quality and with the colors at half the resolution each
//! way (4:2:0), as small screens that take JPEG want them; and the best quality that stays
//! under a size.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-creating-encoder#encoder-options-usage>
//!   (`ImageQuality`, `JpegYCrCbSubsampling`)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wincodec/ne-wincodec-wicjpegycrcbsubsamplingoption>

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGR,
    GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameEncode, IWICBitmapSource,
    WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapPaletteTypeMedianCut,
    WICJpegYCrCbSubsampling420,
};
use windows::Win32::System::Com::StructuredStorage::{
    CreateStreamOnHGlobal, IPropertyBag2, PROPBAG2,
};
use windows::Win32::System::Com::{STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, PWSTR};

use crate::{Pixels, Renderer, Result};

/// The lowest quality [`Renderer::jpeg_within`] goes down to, in percent, and by how much at
/// a time (InfoPanel's and TRCC's).
pub const LOWEST: u32 = 50;
pub const STEP: u32 = 5;

/// Premultiplied pixels over black: what is see-through is dark.
fn on_black(data: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    for p in v.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    v
}

impl Renderer {
    /// `p` as a baseline JPEG with 4:2:0 colors, at `quality` (0 to 1), over black.
    pub fn jpeg(&self, p: &Pixels, quality: f32) -> Result<Vec<u8>> {
        let data = on_black(&p.data);
        self.encode_jpeg(
            &data,
            p.width,
            p.height,
            &GUID_WICPixelFormat32bppPBGRA,
            quality,
        )
    }

    /// As [`Renderer::jpeg_within`], of BGRA pixels that are opaque (their alpha is not
    /// looked at), `width` x `height`, read where they are: nothing is copied first.
    pub fn jpeg_opaque_within(
        &self,
        data: &[u8],
        (width, height): (u32, u32),
        quality: u32,
        cap: usize,
    ) -> Result<(Vec<u8>, u32)> {
        if data.len() < width as usize * height as usize * 4 {
            return Err(crow_win32::Error::empty());
        }
        let mut q = quality.clamp(1, 100);
        loop {
            let j = self.encode_jpeg(
                data,
                width,
                height,
                &GUID_WICPixelFormat32bppBGR,
                q as f32 / 100.0,
            )?;
            if j.len() <= cap || q < LOWEST + STEP {
                return Ok((j, q));
            }
            q -= STEP;
        }
    }

    fn encode_jpeg(
        &self,
        data: &[u8],
        width: u32,
        height: u32,
        source: &GUID,
        quality: f32,
    ) -> Result<Vec<u8>> {
        let wic = self.wic()?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        // SAFETY: the source buffer has `height` rows of `width * 4` bytes (the binding passes
        // its length, which WIC checks against the stride); names and values outlive their calls;
        // the stream is our own in memory, and `stat` and `out` outlive the calls that fill them.
        unsafe {
            let src = wic.CreateBitmapFromMemory(width, height, source, width * 4, data)?;
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let encoder = wic.CreateEncoder(&GUID_ContainerFormatJpeg, core::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame: Option<IWICBitmapFrameEncode> = None;
            let mut options: Option<IPropertyBag2> = None;
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or_else(crow_win32::Error::empty)?;
            let options = options.ok_or_else(crow_win32::Error::empty)?;
            let put = |name: &str, value: VARIANT| -> Result<()> {
                let mut name = crow_win32::wide(name);
                let what = PROPBAG2 {
                    pstrName: PWSTR(name.as_mut_ptr()),
                    ..Default::default()
                };
                options.Write(1, &what, &value)
            };
            put("ImageQuality", VARIANT::from(quality.clamp(0.0, 1.0)))?;
            put(
                "JpegYCrCbSubsampling",
                VARIANT::from(WICJpegYCrCbSubsampling420.0 as u8),
            )?;
            frame.Initialize(&options)?;
            frame.SetSize(width, height)?;
            frame.SetPixelFormat(&mut format)?;
            let c = wic.CreateFormatConverter()?;
            c.Initialize(
                &src,
                &format,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            let source: IWICBitmapSource = c.cast()?;
            frame.WriteSource(&source, core::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let n = u32::try_from(stat.cbSize).map_err(|_| crow_win32::Error::empty())?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut out = vec![0u8; n as usize];
            let mut read = 0;
            stream
                .Read(out.as_mut_ptr().cast(), n, Some(&mut read))
                .ok()?;
            out.truncate(read as usize);
            Ok(out)
        }
    }

    /// As [`Renderer::jpeg`] at `quality` percent, and when that is larger than `cap` bytes,
    /// again [`STEP`] lower each time until it fits or [`LOWEST`] is reached; the last one,
    /// and its quality.
    pub fn jpeg_within(&self, p: &Pixels, quality: u32, cap: usize) -> Result<(Vec<u8>, u32)> {
        let mut q = quality.clamp(1, 100);
        loop {
            let j = self.jpeg(p, q as f32 / 100.0)?;
            if j.len() <= cap || q < LOWEST + STEP {
                return Ok((j, q));
            }
            q -= STEP;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frame header of a JPEG: its marker, size and each component's sampling.
    fn frame_of(j: &[u8]) -> (u8, u16, u16, Vec<u8>) {
        let mut i = 2;
        while i + 4 < j.len() {
            assert_eq!(j[i], 0xFF);
            let marker = j[i + 1];
            let len = usize::from(u16::from_be_bytes([j[i + 2], j[i + 3]]));
            if (0xC0..=0xC2).contains(&marker) {
                let s = &j[i + 4..];
                let h = u16::from_be_bytes([s[1], s[2]]);
                let w = u16::from_be_bytes([s[3], s[4]]);
                let n = usize::from(s[5]);
                let sampling = (0..n).map(|k| s[6 + 3 * k + 1]).collect();
                return (marker, w, h, sampling);
            }
            i += 2 + len;
        }
        panic!("no frame header");
    }

    fn picture(w: u32, h: u32, noise: bool) -> Pixels {
        let mut seed = 0x1234_5678u32;
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let n = if noise { (seed & 0xFF) as u8 } else { 0 };
                let (r, g, b) = ((x % 256) as u8 ^ n, (y % 256) as u8, (x / 8) as u8);
                data.extend_from_slice(&[b, g, r, 255]);
            }
        }
        Pixels {
            width: w,
            height: h,
            data,
        }
    }

    #[test]
    fn baseline_with_colors_at_half() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        let j = r.jpeg(&picture(1920, 462, false), 0.9).unwrap();
        assert_eq!(&j[..2], &[0xFF, 0xD8]);
        assert_eq!(&j[j.len() - 2..], &[0xFF, 0xD9]);
        let (marker, w, h, sampling) = frame_of(&j);
        assert_eq!(marker, 0xC0, "baseline");
        assert_eq!((w, h), (1920, 462));
        assert_eq!(sampling, [0x22, 0x11, 0x11], "4:2:0");
    }

    #[test]
    fn quality_steps_down_until_it_fits() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        let p = picture(1920, 462, true);
        let best = r.jpeg(&p, 0.9).unwrap().len();
        let worst = r.jpeg(&p, 0.5).unwrap().len();
        assert!(worst < best);
        // A cap between them: some quality in between, under it.
        let cap = (best + worst) / 2;
        let (j, q) = r.jpeg_within(&p, 90, cap).unwrap();
        assert!(j.len() <= cap && (LOWEST..90).contains(&q) && q % STEP == 0);
        // Room enough: as asked. None small enough: the lowest, as it is.
        assert_eq!(r.jpeg_within(&p, 90, best).unwrap().1, 90);
        let (j, q) = r.jpeg_within(&p, 90, worst - 1).unwrap();
        assert_eq!((q, j.len()), (LOWEST, worst));
        // Below the lowest it is not lowered.
        assert_eq!(r.jpeg_within(&p, 30, 1).unwrap().1, 30);
    }

    #[test]
    fn opaque_pixels_without_a_copy() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        let p = picture(320, 120, true);
        let (j, q) = r
            .jpeg_opaque_within(&p.data, (320, 120), 90, 1_000_000)
            .unwrap();
        assert_eq!(q, 90);
        let (marker, w, h, sampling) = frame_of(&j);
        assert_eq!((marker, w, h), (0xC0, 320, 120));
        assert_eq!(sampling, [0x22, 0x11, 0x11]);
        // Too few pixels for the size is refused, not read past.
        assert!(
            r.jpeg_opaque_within(&p.data, (320, 121), 90, 1_000_000)
                .is_err()
        );
        // A cap lowers the quality.
        let (small, q) = r
            .jpeg_opaque_within(&p.data, (320, 120), 100, 2000)
            .unwrap();
        assert!(q < 100 && small.len() < j.len() * 2);
    }
}
