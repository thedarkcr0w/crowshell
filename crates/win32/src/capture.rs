//! Screen pictures for the screenshot tool: a copy of what a part of the screen shows now,
//! read through GDI from the desktop's device context (composited content included).
//! Content an app protects from capture (DRM video) comes out black, as Windows intends.
//! <https://learn.microsoft.com/en-us/windows/win32/gdi/capturing-an-image>

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};

use crate::PxRect;
use crate::shell::Bgra;

/// The pixels of `r` (virtual-screen pixels), top-down BGRA with alpha set to 255.
pub fn screen(r: PxRect) -> Option<Bgra> {
    let (w, h) = (r.width(), r.height());
    if w <= 0 || h <= 0 {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: every GDI object created here is released below on every path; `bits` points at
    // the section's w * h * 4 bytes while the bitmap lives, and is copied before it goes.
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
        let result = match CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) if !bits.is_null() => {
                let old = SelectObject(mem, HGDIOBJ(bitmap.0));
                let ok = BitBlt(
                    mem,
                    0,
                    0,
                    w,
                    h,
                    Some(screen),
                    r.left,
                    r.top,
                    SRCCOPY | CAPTUREBLT,
                )
                .is_ok();
                let data = ok.then(|| {
                    let mut v =
                        core::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize)
                            .to_vec();
                    for px in v.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                    v
                });
                SelectObject(mem, old);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                data
            }
            _ => None,
        };
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        result.map(|data| Bgra {
            width: w as u32,
            height: h as u32,
            data,
        })
    }
}

/// A `CF_DIB` (BITMAPINFOHEADER and bottom-up 32-bit rows) of top-down BGRA pixels, for the
/// clipboard.
pub fn to_dib(p: &Bgra) -> Vec<u8> {
    let mut d = Vec::with_capacity(40 + p.data.len());
    d.extend_from_slice(&40u32.to_le_bytes());
    d.extend_from_slice(&(p.width as i32).to_le_bytes());
    d.extend_from_slice(&(p.height as i32).to_le_bytes());
    d.extend_from_slice(&1u16.to_le_bytes());
    d.extend_from_slice(&32u16.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    d.extend_from_slice(&(p.data.len() as u32).to_le_bytes());
    d.extend_from_slice(&[0u8; 16]);
    let row = p.width as usize * 4;
    for y in (0..p.height as usize).rev() {
        d.extend_from_slice(&p.data[y * row..(y + 1) * row]);
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_rows_are_bottom_up() {
        let p = Bgra {
            width: 1,
            height: 2,
            data: vec![1, 2, 3, 255, 4, 5, 6, 255],
        };
        let d = to_dib(&p);
        assert_eq!(d.len(), 48);
        assert_eq!(&d[40..44], &[4, 5, 6, 255]);
        assert_eq!(&d[44..48], &[1, 2, 3, 255]);
    }
}
