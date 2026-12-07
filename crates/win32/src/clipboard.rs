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

/// Posted to a window registered with [`listen`] when the clipboard's contents change.
pub const WM_CLIPBOARDUPDATE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_CLIPBOARDUPDATE;

/// Starts `WM_CLIPBOARDUPDATE` notifications to `win` (until [`stop_listening`] or the
/// window goes).
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-addclipboardformatlistener>
pub fn listen(win: Win) -> crate::Result<()> {
    // SAFETY: a plain call on our own window.
    unsafe { windows::Win32::System::DataExchange::AddClipboardFormatListener(win.hwnd().raw()) }
}

pub fn stop_listening(win: Win) {
    // SAFETY: a plain call on our own window; harmless when not listening.
    let _ = unsafe {
        windows::Win32::System::DataExchange::RemoveClipboardFormatListener(win.hwnd().raw())
    };
}

/// What the clipboard holds, for a history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clip {
    Text(String),
    /// A device-independent bitmap (`CF_DIB`): a BITMAPINFO header, then the pixels.
    Dib(Vec<u8>),
}

fn format_id(name: &str) -> u32 {
    let w = crate::wide(name);
    // SAFETY: NUL-terminated name; registering an existing name returns its id.
    unsafe {
        windows::Win32::System::DataExchange::RegisterClipboardFormatW(windows::core::PCWSTR(
            w.as_ptr(),
        ))
    }
}

/// Copies the bytes of a clipboard format. The clipboard must be open.
///
/// # Safety
/// Call only between `OpenClipboard` and `CloseClipboard`.
unsafe fn data_bytes(format: u32, max: usize) -> Option<Vec<u8>> {
    use windows::Win32::System::Memory::GlobalSize;
    // SAFETY: the clipboard is open (caller's contract); the block is locked only while copied.
    unsafe {
        let h = GetClipboardData(format).ok()?;
        let mem = HGLOBAL(h.0);
        let size = GlobalSize(mem);
        if size == 0 || size > max {
            return None;
        }
        let p = GlobalLock(mem) as *const u8;
        if p.is_null() {
            return None;
        }
        let bytes = core::slice::from_raw_parts(p, size).to_vec();
        let _ = GlobalUnlock(mem);
        Some(bytes)
    }
}

/// The clipboard's text or picture, for a clipboard history. `None` when it holds neither,
/// is busy, or the app that copied marked it private: password managers set
/// "ExcludeClipboardContentFromMonitorProcessing", or "CanIncludeInClipboardHistory" to 0.
/// <https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats#cloud-clipboard-and-clipboard-history-formats>
pub fn read(win: Win) -> Option<Clip> {
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    use windows::Win32::System::Ole::CF_DIB;
    let exclude = format_id("ExcludeClipboardContentFromMonitorProcessing");
    let history = format_id("CanIncludeInClipboardHistory");
    // The app that just copied may still hold the clipboard open for a moment.
    let mut opened = false;
    for _ in 0..3 {
        // SAFETY: a plain call on our own window.
        if unsafe { OpenClipboard(Some(win.hwnd().raw())) }.is_ok() {
            opened = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    if !opened {
        return None;
    }
    // SAFETY: the clipboard is open until CloseClipboard below, on every path.
    let clip = unsafe {
        (|| {
            if IsClipboardFormatAvailable(exclude).is_ok() {
                return None;
            }
            if IsClipboardFormatAvailable(history).is_ok()
                && let Some(b) = data_bytes(history, 64)
                && b.len() >= 4
                && u32::from_le_bytes([b[0], b[1], b[2], b[3]]) == 0
            {
                return None;
            }
            if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok() {
                let b = data_bytes(CF_UNICODETEXT.0 as u32, 16 << 20)?;
                let units: Vec<u16> = b
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .take_while(|&u| u != 0)
                    .collect();
                let s = String::from_utf16_lossy(&units);
                return (!s.trim().is_empty()).then_some(Clip::Text(s));
            }
            if IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok() {
                return data_bytes(CF_DIB.0 as u32, 128 << 20).map(Clip::Dib);
            }
            None
        })()
    };
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    clip
}

/// Replaces the clipboard contents with a device-independent bitmap (`CF_DIB` bytes).
pub fn set_dib(win: Win, dib: &[u8]) -> crate::Result<()> {
    use windows::Win32::System::Ole::CF_DIB;
    // SAFETY: as in `set_text`: the clipboard is closed on every path; the block is handed to
    // the clipboard or freed.
    unsafe {
        OpenClipboard(Some(win.hwnd().raw()))?;
        let result = (|| {
            EmptyClipboard()?;
            let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, dib.len())?;
            let p = GlobalLock(mem) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(mem));
                return Err(crate::Error::from_thread());
            }
            core::ptr::copy_nonoverlapping(dib.as_ptr(), p, dib.len());
            let _ = GlobalUnlock(mem);
            if let Err(e) = SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(mem.0))) {
                let _ = GlobalFree(Some(mem));
                return Err(e);
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}
