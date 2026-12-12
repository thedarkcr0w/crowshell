//! Pictures that are lists of drawing commands: Windows metafiles (what WordPad saved the
//! pictures of a document as) and enhanced ones, drawn into pixels by GDI. Blocking: on a
//! worker thread.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-setwinmetafilebits>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-setenhmetafilebits>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-playenhmetafile>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-metafilepict>

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteEnhMetaFile, DeleteObject, GdiFlush, HENHMETAFILE, HGDIOBJ, PatBlt,
    PlayEnhMetaFile, SelectObject, SetEnhMetaFileBits, WHITENESS,
};
use windows::Win32::System::DataExchange::{METAFILEPICT, SetWinMetaFileBits};

use crate::shell::Bgra;

/// What a metafile is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A Windows metafile without its placeable header (RTF's `\wmetafileN`): the mapping
    /// mode `N`, and the size meant (hundredths of a millimetre, RTF's `\picw` and `\pich`).
    Windows { mode: i32, size: (i32, i32) },
    /// An enhanced metafile (`\emfblip`).
    Enhanced,
}

/// The largest picture drawn, either way.
const MOST: u32 = 8192;

/// Draws a metafile into `w` x `h` pixels on white: top-down BGRA, every pixel opaque. None
/// when it is no metafile or GDI can't draw it.
pub fn draw(data: &[u8], kind: Kind, w: u32, h: u32) -> Option<Bgra> {
    if data.is_empty() || w == 0 || h == 0 || w > MOST || h > MOST {
        return None;
    }
    // SAFETY: `data` and the description outlive the calls, which copy what they need; the
    // handle is deleted below.
    let meta: HENHMETAFILE = unsafe {
        match kind {
            Kind::Windows { mode, size } => {
                let pict = METAFILEPICT {
                    mm: mode,
                    xExt: size.0,
                    yExt: size.1,
                    ..Default::default()
                };
                SetWinMetaFileBits(data, None, Some(&pict))
            }
            Kind::Enhanced => SetEnhMetaFileBits(data),
        }
    };
    if meta.is_invalid() {
        return None;
    }
    let (wi, hi) = (w as i32, h as i32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: wi,
            biHeight: -hi, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: every GDI object made here is released below on every path; `bits` points at
    // the section's w * h * 4 bytes while the bitmap lives, and is copied before it goes.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
        let result = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) if !dc.is_invalid() && !bits.is_null() => {
                let old = SelectObject(dc, HGDIOBJ(bitmap.0));
                let _ = PatBlt(dc, 0, 0, wi, hi, WHITENESS);
                let all = RECT {
                    left: 0,
                    top: 0,
                    right: wi,
                    bottom: hi,
                };
                let ok = PlayEnhMetaFile(dc, meta, &all).as_bool();
                let _ = GdiFlush();
                let data = ok.then(|| {
                    let n = w as usize * h as usize * 4;
                    let mut v = core::slice::from_raw_parts(bits as *const u8, n).to_vec();
                    for px in v.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                    v
                });
                SelectObject(dc, old);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                data
            }
            Ok(bitmap) => {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                None
            }
            Err(_) => None,
        };
        if !dc.is_invalid() {
            let _ = DeleteDC(dc);
        }
        let _ = DeleteEnhMetaFile(Some(meta));
        result.map(|data| Bgra {
            width: w,
            height: h,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Windows metafile of one red rectangle on its whole place.
    fn red_box() -> Vec<u8> {
        let words = |v: &[u16]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let records: Vec<Vec<u16>> = vec![
            // SetWindowOrg 0, 0; SetWindowExt 100, 100.
            vec![5, 0, 0x020B, 0, 0],
            vec![5, 0, 0x020C, 100, 100],
            // CreateBrushIndirect: solid, red.
            vec![7, 0, 0x02FC, 0, 0x00FF, 0, 0],
            // SelectObject 0.
            vec![4, 0, 0x012D, 0],
            // A pen of nothing: CreatePenIndirect PS_NULL, then SelectObject 1.
            vec![8, 0, 0x02FA, 5, 0, 0, 0, 0],
            vec![4, 0, 0x012D, 1],
            // Rectangle (bottom, right, top, left).
            vec![7, 0, 0x041B, 101, 101, 0, 0],
            // The end.
            vec![3, 0, 0],
        ];
        let body: Vec<u16> = records.concat();
        let size = 9 + body.len() as u32;
        let mut head = vec![1u16, 9, 0x0300];
        head.extend([size as u16, (size >> 16) as u16, 2, 8, 0, 0]);
        [words(&head), words(&body)].concat()
    }

    #[test]
    fn drawn_by_gdi() {
        let kind = Kind::Windows {
            mode: 8,
            size: (1000, 1000),
        };
        let p = draw(&red_box(), kind, 20, 10).unwrap();
        assert_eq!((p.width, p.height, p.data.len()), (20, 10, 800));
        // Red in the middle (BGRA), all of it opaque.
        let mid = (5 * 20 + 10) * 4;
        assert_eq!(&p.data[mid..mid + 4], &[0, 0, 255, 255]);
        assert!(p.data.chunks(4).all(|c| c[3] == 255));
        // What is no metafile.
        assert!(draw(&[1, 2, 3], kind, 20, 10).is_none());
        assert!(draw(&[1, 2, 3], Kind::Enhanced, 20, 10).is_none());
        assert!(draw(&red_box(), kind, 0, 10).is_none());
        assert!(draw(&red_box(), kind, 9000, 10).is_none());
    }
}
