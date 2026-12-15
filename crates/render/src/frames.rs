//! Pictures one after the other, for what is shown on a small screen that has no Direct2D of
//! its own: an animated GIF read a frame at a time (only its canvas is kept, never all of its
//! frames), and part of a picture at another size, written into a buffer that is used again.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-codec-native-pixel-formats>
//! - <https://learn.microsoft.com/en-us/windows/win32/wic/-wic-codec-metadataquerylanguage>
//!   (`/logscrdesc`, `/imgdesc`, `/grctlext`)

use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatGif, GUID_WICPixelFormat8bppIndexed, GUID_WICPixelFormat32bppPBGRA,
    IWICBitmapDecoder, IWICBitmapFrameEncode, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeFixedWebPalette, WICRect,
};
use windows::core::{Interface, PCWSTR};

use crate::photo::{compose, frame_size, number, read_pixels};
use crate::{Pixels, Renderer, Result};

/// The largest GIF canvas that is read (its frames are composed on it): 16 megapixels.
const MOST_CANVAS: u64 = 16 * 1024 * 1024;

/// A frame's disposal, its part of the canvas, and what was there before it (disposal 3).
type After = (u32, (u32, u32, u32, u32), Option<Vec<u8>>);

/// An animated GIF, read a frame at a time.
pub struct Gif {
    decoder: IWICBitmapDecoder,
    count: u32,
    next: u32,
    canvas: Pixels,
    /// What the last frame asked to be done after it was shown: clear its part (2), or put
    /// back what was there before it (3, with that part).
    after: Option<After>,
}

impl Renderer {
    /// Opens a GIF to be read frame by frame; also one of a single frame.
    pub fn open_gif(&self, path: &str) -> Result<Gif> {
        let decoder = self.decoder(path)?;
        // SAFETY: live WIC objects; out-pointers outlive their calls.
        unsafe {
            let count = decoder.GetFrameCount()?;
            if count == 0 {
                return Err(crow_win32::Error::empty());
            }
            let first = frame_size(&decoder.GetFrame(0)?)?;
            let q = decoder.GetMetadataQueryReader().ok();
            let screen = |name| q.as_ref().and_then(|q| number(q, name)).filter(|&n| n > 0);
            let w = screen("/logscrdesc/Width").unwrap_or(first.0);
            let h = screen("/logscrdesc/Height").unwrap_or(first.1);
            if u64::from(w) * u64::from(h) > MOST_CANVAS {
                return Err(crow_win32::Error::empty());
            }
            Ok(Gif {
                decoder,
                count,
                next: 0,
                canvas: Pixels {
                    width: w,
                    height: h,
                    data: vec![0; w as usize * h as usize * 4],
                },
                after: None,
            })
        }
    }

    /// The part `crop` (x, y, width, height) of `p` scaled to `scaled`, written into `into`
    /// (made as large as the part is; what it held is not kept).
    pub fn resized_part(
        &self,
        p: &Pixels,
        scaled: (u32, u32),
        crop: (u32, u32, u32, u32),
        into: &mut Vec<u8>,
    ) -> Result<()> {
        let (sw, sh) = (scaled.0.max(1), scaled.1.max(1));
        let (cx, cy) = (crop.0.min(sw - 1), crop.1.min(sh - 1));
        let (cw, ch) = (crop.2.clamp(1, sw - cx), crop.3.clamp(1, sh - cy));
        into.clear();
        into.resize(cw as usize * ch as usize * 4, 0);
        let wic = self.wic()?;
        // SAFETY: the source buffer is `height` rows of `width * 4` bytes, as `Pixels` says
        // (the binding passes its length, which WIC checks); the rectangle lies within the
        // scaled picture, and `into` has room for exactly it at a stride of `cw * 4`.
        unsafe {
            let src = wic.CreateBitmapFromMemory(
                p.width,
                p.height,
                &GUID_WICPixelFormat32bppPBGRA,
                p.width * 4,
                &p.data,
            )?;
            let rc = WICRect {
                X: cx as i32,
                Y: cy as i32,
                Width: cw as i32,
                Height: ch as i32,
            };
            if (sw, sh) == (p.width, p.height) {
                src.CopyPixels(&rc, cw * 4, into)?;
            } else {
                let scaler = wic.CreateBitmapScaler()?;
                scaler.Initialize(&src, sw, sh, WICBitmapInterpolationModeFant)?;
                scaler.CopyPixels(&rc, cw * 4, into)?;
            }
        }
        Ok(())
    }
}

impl Renderer {
    /// Writes pictures of one size as the frames of a GIF in Windows' web colors (for
    /// checks: the frames have no delays).
    pub fn write_gif(&self, frames: &[Pixels], path: &str) -> Result<()> {
        let wic = self.wic()?;
        let path = crow_win32::wide(path);
        // SAFETY: every WIC object is released on drop; each source buffer is `height` rows of
        // `width * 4` bytes (WIC checks the length the binding passes); the path is
        // NUL-terminated and outlives the call.
        unsafe {
            let palette = wic.CreatePalette()?;
            palette.InitializePredefined(WICBitmapPaletteTypeFixedWebPalette, false)?;
            let stream = wic.CreateStream()?;
            stream.InitializeFromFilename(PCWSTR(path.as_ptr()), GENERIC_WRITE.0)?;
            let encoder = wic.CreateEncoder(&GUID_ContainerFormatGif, core::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            for p in frames {
                let src = wic.CreateBitmapFromMemory(
                    p.width,
                    p.height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    p.width * 4,
                    &p.data,
                )?;
                let conv = wic.CreateFormatConverter()?;
                conv.Initialize(
                    &src,
                    &GUID_WICPixelFormat8bppIndexed,
                    WICBitmapDitherTypeNone,
                    &palette,
                    0.0,
                    WICBitmapPaletteTypeFixedWebPalette,
                )?;
                let mut frame: Option<IWICBitmapFrameEncode> = None;
                encoder.CreateNewFrame(&mut frame, core::ptr::null_mut())?;
                let frame = frame.ok_or_else(crow_win32::Error::empty)?;
                frame.Initialize(None)?;
                frame.SetSize(p.width, p.height)?;
                let mut format = GUID_WICPixelFormat8bppIndexed;
                frame.SetPixelFormat(&mut format)?;
                frame.SetPalette(&palette)?;
                frame.WriteSource(&conv, core::ptr::null())?;
                frame.Commit()?;
            }
            encoder.Commit()
        }
    }
}

impl Gif {
    /// How many frames it has: one is a still picture.
    pub fn frames(&self) -> u32 {
        self.count
    }

    /// The size of its canvas.
    pub fn size(&self) -> (u32, u32) {
        (self.canvas.width, self.canvas.height)
    }

    /// The frames composed so far: what is shown.
    pub fn canvas(&self) -> &Pixels {
        &self.canvas
    }

    /// Composes the next frame on the canvas; how long it shows, in milliseconds. `None` at
    /// the end (then [`Gif::rewind`]).
    pub fn step(&mut self, r: &Renderer) -> Result<Option<u32>> {
        if self.next >= self.count {
            return Ok(None);
        }
        let wic = r.wic()?;
        let size = self.size();
        if let Some((disposal, (left, top, fw, fh), before)) = self.after.take() {
            let part = Pixels {
                width: fw,
                height: fh,
                data: before.unwrap_or_default(),
            };
            match disposal {
                2 => compose(&mut self.canvas.data, size, &part, (left, top), true),
                3 if !part.data.is_empty() => put(&mut self.canvas, &part, (left, top)),
                _ => {}
            }
        }
        // SAFETY: live WIC objects; buffers are sized for the frames read into them.
        unsafe {
            let f = self.decoder.GetFrame(self.next)?;
            let (fw, fh) = frame_size(&f)?;
            if u64::from(fw) * u64::from(fh) > MOST_CANVAS {
                return Err(crow_win32::Error::empty());
            }
            let m = f.GetMetadataQueryReader().ok();
            let n = |name| m.as_ref().and_then(|m| number(m, name));
            let left = n("/imgdesc/Left").unwrap_or(0);
            let top = n("/imgdesc/Top").unwrap_or(0);
            let delay = n("/grctlext/Delay").unwrap_or(0);
            let disposal = n("/grctlext/Disposal").unwrap_or(0);
            let px = read_pixels(wic, &f.cast()?, fw, fh)?;
            let before = (disposal == 3).then(|| take(&self.canvas, (left, top, fw, fh)));
            compose(&mut self.canvas.data, size, &px, (left, top), false);
            self.after = Some((disposal, (left, top, fw, fh), before));
            self.next += 1;
            // Browsers show "as fast as possible" (0 or 10 ms) as 100 ms.
            Ok(Some(if delay < 2 { 100 } else { delay * 10 }))
        }
    }

    /// From the first frame again.
    pub fn rewind(&mut self) {
        self.next = 0;
        self.after = None;
        self.canvas.data.fill(0);
    }
}

/// The part of the canvas a frame covers, as it is: put back after it (GIF disposal 3).
fn take(canvas: &Pixels, (left, top, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h.min(canvas.height.saturating_sub(top)) {
        let n = w.min(canvas.width.saturating_sub(left)) as usize * 4;
        let s = ((y + top) * canvas.width + left) as usize * 4;
        let d = (y * w) as usize * 4;
        out[d..d + n].copy_from_slice(&canvas.data[s..s + n]);
    }
    out
}

/// Puts `part` on the canvas at `(left, top)`, see-through pixels too.
fn put(canvas: &mut Pixels, part: &Pixels, (left, top): (u32, u32)) {
    for y in 0..part.height.min(canvas.height.saturating_sub(top)) {
        let n = part.width.min(canvas.width.saturating_sub(left)) as usize * 4;
        let d = ((y + top) * canvas.width + left) as usize * 4;
        let s = (y * part.width) as usize * 4;
        canvas.data[d..d + n].copy_from_slice(&part.data[s..s + n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> Pixels {
        Pixels {
            width: w,
            height: h,
            data: c.repeat((w * h) as usize),
        }
    }

    #[test]
    fn parts_at_another_size() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        // Left half red, right half blue.
        let mut p = solid(8, 4, [0, 0, 255, 255]);
        for y in 0..4 {
            for x in 4..8 {
                let i = (y * 8 + x) * 4;
                p.data[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let mut into = vec![9u8; 3];
        // Twice as large; the right half's middle.
        r.resized_part(&p, (16, 8), (10, 2, 4, 4), &mut into)
            .unwrap();
        assert_eq!(into.len(), 4 * 4 * 4);
        assert!(into.chunks(4).all(|c| c[0] > 200 && c[2] < 50));
        // As large as it is: a plain copy of the part.
        r.resized_part(&p, (8, 4), (0, 0, 2, 2), &mut into).unwrap();
        assert_eq!(into, [0, 0, 255, 255].repeat(4));
        // A part that goes past the picture is kept within it.
        r.resized_part(&p, (8, 4), (6, 3, 10, 10), &mut into)
            .unwrap();
        assert_eq!(into.len(), 2 * 4);
    }

    #[test]
    fn gifs_frame_by_frame() {
        let _com = crow_win32::com::init_mta();
        let r = Renderer::new().unwrap();
        let dir = std::env::temp_dir().join(format!("crow-gif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.gif");
        let path = path.to_str().unwrap();
        let red = solid(6, 4, [0, 0, 255, 255]);
        let blue = solid(6, 4, [255, 0, 0, 255]);
        r.write_gif(&[red, blue], path).unwrap();
        let mut g = r.open_gif(path).unwrap();
        assert_eq!((g.frames(), g.size()), (2, (6, 4)));
        assert_eq!(g.step(&r).unwrap(), Some(100));
        assert!(g.canvas().data[2] > 200 && g.canvas().data[0] < 50);
        assert!(g.step(&r).unwrap().is_some());
        assert!(g.canvas().data[0] > 200 && g.canvas().data[2] < 50);
        assert_eq!(g.step(&r).unwrap(), None);
        g.rewind();
        assert!(g.step(&r).unwrap().is_some());
        assert!(g.canvas().data[2] > 200);
        drop(g);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(r.open_gif("Z:\\nothing\\there.gif").is_err());
    }

    #[test]
    fn parts_go_back() {
        let mut c = solid(4, 4, [1, 1, 1, 1]);
        let was = take(&c, (1, 1, 2, 2));
        c.data.fill(7);
        put(
            &mut c,
            &Pixels {
                width: 2,
                height: 2,
                data: was,
            },
            (1, 1),
        );
        assert_eq!(&c.data[(4 + 1) * 4..(4 + 1) * 4 + 4], &[1, 1, 1, 1]);
        assert_eq!(&c.data[..4], &[7, 7, 7, 7]);
        // Past the edge is left out.
        let edge = take(&c, (3, 3, 2, 2));
        assert_eq!(edge.len(), 16);
    }
}
