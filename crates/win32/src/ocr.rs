//! The words in a picture, read by Windows' own text recognition, on this PC.
//! Blocking: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.media.ocr.ocrengine>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.graphics.imaging.softwarebitmap.createcopyfrombuffer>

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use crate::shell::Bgra;

/// A line of text and the rectangle around it, in the picture's pixels.
#[derive(Clone, PartialEq, Debug)]
pub struct Line {
    pub text: String,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// The lines of text in a picture, in reading order. `Err` when Windows has no language it can
/// read in.
pub fn read(picture: &Bgra) -> crate::Result<Vec<Line>> {
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let most = OcrEngine::MaxImageDimension()?;
    // Small writing is read better when it is larger; what is too large has to be smaller.
    let longest = picture.width.max(picture.height).max(1);
    let k = if longest * 2 <= most.min(3000) {
        2
    } else {
        1
    };
    let (data, w, h, scale) = fitted(picture, most, k);
    let writer = DataWriter::new()?;
    writer.WriteBytes(&data)?;
    let buffer = writer.DetachBuffer()?;
    let format = BitmapPixelFormat::Bgra8;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, format, w as i32, h as i32)?;
    let found = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    for line in found.Lines()? {
        let mut l = Line {
            text: line.Text()?.to_string_lossy(),
            left: f32::MAX,
            top: f32::MAX,
            right: 0.0,
            bottom: 0.0,
        };
        for word in line.Words()? {
            let r = word.BoundingRect()?;
            l.left = l.left.min(r.X / scale);
            l.top = l.top.min(r.Y / scale);
            l.right = l.right.max((r.X + r.Width) / scale);
            l.bottom = l.bottom.max((r.Y + r.Height) / scale);
        }
        lines.push(l);
    }
    Ok(lines)
}

/// The picture `k` times as large, or made to fit `most`; and how much larger it is.
fn fitted(p: &Bgra, most: u32, k: u32) -> (Vec<u8>, u32, u32, f32) {
    let longest = p.width.max(p.height).max(1);
    let scale = if longest > most {
        most as f32 / longest as f32
    } else {
        k as f32
    };
    if scale == 1.0 {
        return (p.data.clone(), p.width, p.height, 1.0);
    }
    let side = |v: u32| ((v as f32 * scale) as u32).max(1);
    let (w, h) = (side(p.width), side(p.height));
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let sy = ((y as f32 + 0.5) / scale - 0.5).clamp(0.0, p.height as f32 - 1.0);
        let (y0, fy) = (sy as usize, sy.fract());
        let y1 = (y0 + 1).min(p.height as usize - 1);
        for x in 0..w {
            let sx = ((x as f32 + 0.5) / scale - 0.5).clamp(0.0, p.width as f32 - 1.0);
            let (x0, fx) = (sx as usize, sx.fract());
            let x1 = (x0 + 1).min(p.width as usize - 1);
            let at = |x: usize, y: usize, c: usize| {
                f32::from(p.data[(y * p.width as usize + x) * 4 + c])
            };
            for c in 0..3 {
                let top = at(x0, y0, c) * (1.0 - fx) + at(x1, y0, c) * fx;
                let low = at(x0, y1, c) * (1.0 - fx) + at(x1, y1, c) * fx;
                data.push((top * (1.0 - fy) + low * fy) as u8);
            }
            data.push(255);
        }
    }
    (data, w, h, scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales() {
        let p = Bgra {
            width: 2,
            height: 1,
            data: vec![0, 0, 0, 255, 200, 200, 200, 255],
        };
        let (d, w, h, k) = fitted(&p, 100, 2);
        assert_eq!((w, h, k), (4, 2, 2.0));
        assert_eq!(d.len(), 32);
        assert_eq!((d[0], d[12]), (0, 200));
        assert_eq!(fitted(&p, 1, 2).1, 1);
    }
}
