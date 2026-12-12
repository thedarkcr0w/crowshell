//! Window and file icons.
//!
//! Icons of other processes' windows are borrowed: the owning window can destroy them at
//! any time. `HICON`s are USER handles validated by the system, so a stale one makes the
//! consumer (for example WIC) fail instead of reading freed memory. Copy the pixels out
//! immediately and do not keep an [`Icon`] around.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::UI::Shell::{ExtractIconExW, SHDefExtractIconW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, HICON, ICON_BIG,
    ICON_SMALL, ICON_SMALL2, ICONINFO, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};
use windows::core::PCWSTR;

use crate::{Hwnd, wide};

pub struct Icon {
    handle: HICON,
    owned: bool,
}

impl Icon {
    /// Borrows an icon owned elsewhere (not destroyed on drop).
    pub(crate) fn borrowed(handle: HICON) -> Self {
        Self {
            handle,
            owned: false,
        }
    }

    /// Takes over an icon Windows made for us.
    pub(crate) fn owned(handle: HICON) -> Self {
        Self {
            handle,
            owned: true,
        }
    }

    /// The raw handle, for `crow-render`'s reviewed FFI.
    pub fn raw(&self) -> HICON {
        self.handle
    }

    /// An icon of our own from a picture: premultiplied BGRA, rows from the top, as
    /// `crow-render` draws them. `None` when the size doesn't match or Windows says no.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-createiconindirect>
    pub fn from_pixels(width: u32, height: u32, premultiplied: &[u8]) -> Option<Self> {
        let n = width as usize * height as usize;
        if n == 0 || width > 1024 || height > 1024 || premultiplied.len() != n * 4 {
            return None;
        }
        // Icons have their alpha apart.
        let mut color = premultiplied.to_vec();
        for px in color.as_chunks_mut::<4>().0 {
            let a = u32::from(px[3]);
            if a > 0 && a < 255 {
                for c in &mut px[..3] {
                    *c = (u32::from(*c) * 255 / a).min(255) as u8;
                }
            }
        }
        // A mask of nothing: the alpha says what is seen. Rows of whole words.
        let mask = vec![0u8; (width as usize).div_ceil(16) * 2 * height as usize];
        let (w, h) = (width as i32, height as i32);
        // SAFETY: both buffers hold whole bitmaps of that size (32 bits a pixel, and 1 bit a
        // pixel in rows of 16-bit words); the bitmaps are copied by CreateIconIndirect and
        // deleted once after it.
        unsafe {
            let bits = CreateBitmap(w, h, 1, 32, Some(color.as_ptr().cast()));
            let empty = CreateBitmap(w, h, 1, 1, Some(mask.as_ptr().cast()));
            let icon = match bits.is_invalid() || empty.is_invalid() {
                true => None,
                false => CreateIconIndirect(&ICONINFO {
                    fIcon: true.into(),
                    xHotspot: 0,
                    yHotspot: 0,
                    hbmMask: empty,
                    hbmColor: bits,
                })
                .ok(),
            };
            for b in [bits, empty] {
                if !b.is_invalid() {
                    let _ = DeleteObject(b.into());
                }
            }
            icon.map(Self::owned)
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: owned icons come from ExtractIconExW, which hands ownership to us.
            let _ = unsafe { DestroyIcon(self.handle) };
        }
    }
}

/// The icon a window shows for itself, largest first: `WM_GETICON` (big, small2, small), then
/// the window class icons. `timeout_ms` bounds the wait for a busy window; hung windows
/// return at once (`SMTO_ABORTIFHUNG`). Returns `None` when the window has no icon.
pub fn window_icon(h: Hwnd, timeout_ms: u32) -> Option<Icon> {
    for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut result = 0usize;
        // SAFETY: WM_GETICON carries no pointers; `result` outlives the call.
        let sent = unsafe {
            SendMessageTimeoutW(
                h.raw(),
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                timeout_ms,
                Some(&mut result),
            )
        };
        if sent.0 == 0 {
            break; // timed out or hung: do not wait again for the other sizes
        }
        if result != 0 {
            return Some(Icon {
                handle: HICON(result as *mut core::ffi::c_void),
                owned: false,
            });
        }
    }
    for index in [GCLP_HICON, GCLP_HICONSM] {
        // SAFETY: reads a class field; a stale handle returns 0.
        let v = unsafe { GetClassLongPtrW(h.raw(), index) };
        if v != 0 {
            return Some(Icon {
                handle: HICON(v as *mut core::ffi::c_void),
                owned: false,
            });
        }
    }
    None
}

/// The first large icon embedded in an executable or other file.
pub fn file_icon(path: &str) -> Option<Icon> {
    let path = wide(path);
    let mut large = HICON::default();
    // SAFETY: the path is NUL-terminated and outlives the call; one icon is written to
    // `large`, which we then own.
    let n = unsafe { ExtractIconExW(PCWSTR(path.as_ptr()), 0, Some(&mut large), None, 1) };
    (n != 0 && n != u32::MAX && !large.is_invalid()).then_some(Icon {
        handle: large,
        owned: true,
    })
}

/// How many icons a file has (an `.ico` one, a program or library many): 0 when it has none
/// or can't be read.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-extracticonexw>
pub fn count(path: &str) -> u32 {
    let path = wide(path);
    // SAFETY: the path is NUL-terminated and outlives the call; with -1 and no places for
    // icons the function only counts them.
    let n = unsafe { ExtractIconExW(PCWSTR(path.as_ptr()), -1, None, None, 0) };
    if n == u32::MAX { 0 } else { n }
}

/// The icon of a kind of file ("x.txt") or of folders, whether there is one or not.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shgetfileinfow>
pub fn of_kind(name: &str, is_dir: bool) -> Option<Icon> {
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
    use windows::Win32::UI::Shell::{
        SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW,
    };
    let w = wide(name);
    let mut info = SHFILEINFOW::default();
    let kind = match is_dir {
        true => FILE_ATTRIBUTE_DIRECTORY,
        false => FILE_ATTRIBUTE_NORMAL,
    };
    // SAFETY: NUL-terminated name; `info` and its size are passed together; the icon is ours.
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            kind,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        )
    };
    (ok != 0 && !info.hIcon.is_invalid()).then(|| Icon::owned(info.hIcon))
}

/// The little arrow Windows puts on shortcuts, as a whole icon of `px` x `px` pixels to lay
/// over the shortcut's own.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shgetstockiconinfo>
pub fn shortcut_arrow(px: u32) -> Option<Icon> {
    use windows::Win32::UI::Shell::{
        SHGSI_ICONLOCATION, SHGetStockIconInfo, SHSTOCKICONINFO, SIID_LINK,
    };
    let mut info = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    let mut large = HICON::default();
    // SAFETY: the structure has its size set and outlives both calls; its path is
    // NUL-terminated; only the large icon is requested, and we own it on success.
    let hr = unsafe {
        SHGetStockIconInfo(SIID_LINK, SHGSI_ICONLOCATION, &mut info).ok()?;
        SHDefExtractIconW(
            PCWSTR(info.szPath.as_ptr()),
            info.iIcon,
            0,
            Some(&mut large),
            None,
            px & 0xFFFF,
        )
    };
    (hr.is_ok() && hr.0 == 0 && !large.is_invalid()).then_some(Icon {
        handle: large,
        owned: true,
    })
}

/// The first icon of a file rendered at `px` x `px` pixels (`SHDefExtractIconW`), picking the
/// best embedded size. Use this for crisp icons at high DPI.
pub fn file_icon_sized(path: &str, px: u32) -> Option<Icon> {
    resource(path, 0, px)
}

/// Icon `at` of a file: counted from 0, or the number of a resource below 0.
pub fn resource(path: &str, at: i32, px: u32) -> Option<Icon> {
    let path = wide(path);
    let mut large = HICON::default();
    // SAFETY: the path is NUL-terminated and outlives the call; only the large icon is
    // requested (low word of the size), and we own it on success.
    let hr = unsafe {
        SHDefExtractIconW(
            PCWSTR(path.as_ptr()),
            at,
            0,
            Some(&mut large),
            None,
            px & 0xFFFF,
        )
    };
    (hr.is_ok() && hr.0 == 0 && !large.is_invalid()).then_some(Icon {
        handle: large,
        owned: true,
    })
}
