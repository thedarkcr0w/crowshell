//! Plain-text clipboard reads and writes (Microsoft Learn: "Using the Clipboard",
//! `GetClipboardData` and `SetClipboardData` with `CF_UNICODETEXT`).

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use crate::Win;

/// Replaces the clipboard contents with `text`, owned by `win`.
pub fn set_text(win: Win, text: &str) -> crate::Result<()> {
    let units: Vec<u16> = text.encode_utf16().chain(core::iter::once(0)).collect();
    let bytes = units.len() * 2;
    // SAFETY: the clipboard is opened and closed on every path below; the global block is either
    // handed to the clipboard (which then owns it) or freed here.
    unsafe {
        OpenClipboard(Some(win.hwnd().raw()))?;
        let result = (|| {
            EmptyClipboard()?;
            let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes)?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() {
                let _ = GlobalFree(Some(mem));
                return Err(crate::Error::from_thread());
            }
            core::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
            let _ = GlobalUnlock(mem);
            if let Err(e) = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0))) {
                let _ = GlobalFree(Some(mem));
                return Err(e);
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

/// The clipboard's text, if it holds any.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboarddata>
pub fn get_text(win: Win) -> Option<String> {
    // SAFETY: the clipboard is closed on every path; the data block is locked only while read
    // and stays owned by the clipboard.
    unsafe {
        OpenClipboard(Some(win.hwnd().raw())).ok()?;
        let text = (|| {
            let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let mem = HGLOBAL(h.0);
            let p = GlobalLock(mem) as *const u16;
            if p.is_null() {
                return None;
            }
            let mut n = 0usize;
            while *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(core::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(mem);
            Some(s)
        })();
        let _ = CloseClipboard();
        text
    }
}
