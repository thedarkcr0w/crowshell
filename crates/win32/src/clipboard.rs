//! Plain-text clipboard reads and writes (Microsoft Learn: "Using the Clipboard",
//! `GetClipboardData` and `SetClipboardData` with `CF_UNICODETEXT`).

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use crate::Win;

/// Opens the clipboard. Another program may have it for a moment (the one that copied last,
/// or one that reads along what is copied), so that is not the end of it right away.
fn open(owner: Option<windows::Win32::Foundation::HWND>) -> crate::Result<()> {
    let mut tries = 0;
    loop {
        // SAFETY: a window of ours, or none.
        match unsafe { OpenClipboard(owner) } {
            Err(_) if tries < 12 => tries += 1,
            r => return r,
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
}

/// Puts the same thing on the clipboard in several formats, owned by `win`.
fn set_all(win: Win, blocks: &[(u32, &[u8])]) -> crate::Result<()> {
    open(Some(win.hwnd().raw()))?;
    // SAFETY: the clipboard is closed on every path; each block is handed to the clipboard
    // (which then owns it) or freed here.
    unsafe {
        let result = (|| {
            EmptyClipboard()?;
            for (format, bytes) in blocks {
                let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
                let p = GlobalLock(mem) as *mut u8;
                if p.is_null() {
                    let _ = GlobalFree(Some(mem));
                    return Err(crate::Error::from_thread());
                }
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                let _ = GlobalUnlock(mem);
                if let Err(e) = SetClipboardData(*format, Some(HANDLE(mem.0))) {
                    let _ = GlobalFree(Some(mem));
                    return Err(e);
                }
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Replaces the clipboard contents with `text`, owned by `win`.
pub fn set_text(win: Win, text: &str) -> crate::Result<()> {
    let units: Vec<u16> = text.encode_utf16().chain(core::iter::once(0)).collect();
    let bytes = units.len() * 2;
    // SAFETY: the clipboard is opened and closed on every path below; the global block is either
    // handed to the clipboard (which then owns it) or freed here.
    unsafe {
        open(Some(win.hwnd().raw()))?;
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
    // SAFETY: the clipboard is open while it is read, and closed on every path.
    unsafe {
        open(Some(win.hwnd().raw())).ok()?;
        let data = data_bytes(CF_UNICODETEXT.0 as u32, usize::MAX);
        let _ = CloseClipboard();
        Some(text_of(&data?))
    }
}

/// Text as the clipboard has it: up to its NUL, or all of it where a program forgot that.
fn text_of(data: &[u8]) -> String {
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// What programs call formatted text on the clipboard.
/// <https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats>
const RTF: &str = "Rich Text Format";

/// Puts a text on the clipboard together with how it looks (RTF), owned by `win`.
pub fn set_rich(win: Win, text: &str, rtf: &str) -> crate::Result<()> {
    set_rich_picture(win, text, rtf, &[])
}

/// The same, and a picture (`CF_DIB` bytes; none when empty) for programs that take only
/// pictures: what a picture by itself in a text is.
pub fn set_rich_picture(win: Win, text: &str, rtf: &str, dib: &[u8]) -> crate::Result<()> {
    use windows::Win32::System::Ole::CF_DIB;
    let units: Vec<u8> = text
        .encode_utf16()
        .chain(core::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut rtf = rtf.as_bytes().to_vec();
    rtf.push(0);
    let mut blocks = vec![
        (CF_UNICODETEXT.0 as u32, &units[..]),
        (format_id(RTF), &rtf[..]),
    ];
    if !dib.is_empty() {
        blocks.push((CF_DIB.0 as u32, dib));
    }
    set_all(win, &blocks)
}

/// The formatted text on the clipboard (RTF), if there is any.
pub fn get_rich(win: Win) -> Option<Vec<u8>> {
    let format = format_id(RTF);
    // SAFETY: the clipboard is closed again on every path.
    unsafe {
        open(Some(win.hwnd().raw())).ok()?;
        let data = data_bytes(format, 64 << 20);
        let _ = CloseClipboard();
        let mut data = data?;
        let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
        data.truncate(end);
        (!data.is_empty()).then_some(data)
    }
}

/// The text a browser copied, with its tags: the whole block, its header included.
/// <https://learn.microsoft.com/en-us/windows/win32/dataxchg/html-clipboard-format>
pub fn get_html(win: Win) -> Option<String> {
    let format = format_id("HTML Format");
    open(Some(win.hwnd().raw())).ok()?;
    // SAFETY: the clipboard is open while it is read, and closed after.
    let data = unsafe {
        let data = data_bytes(format, 64 << 20);
        let _ = CloseClipboard();
        data?
    };
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    Some(String::from_utf8_lossy(&data[..end]).into_owned())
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
///
/// Waits for the program that copied: many only make what they copied when it is asked for,
/// and Remote Desktop fetches it from the other PC first. See [`Reader`].
pub fn read(win: Win) -> Option<Clip> {
    read_for(Some(win.hwnd().raw()))
}

/// Reads the clipboard on a thread of its own, for a window that can't wait until the program
/// that copied answers ([`read`]).
pub struct Reader {
    ask: std::sync::mpsc::Sender<()>,
    read: std::sync::mpsc::Receiver<Clip>,
}

impl Reader {
    /// `msg` is posted to `win` when there is something to [`Reader::take`]. The thread ends
    /// with this, once the last program it waits for has answered.
    pub fn start(win: Win, msg: u32) -> std::io::Result<Self> {
        let (ask, asked) = std::sync::mpsc::channel();
        let (tx, read) = std::sync::mpsc::channel();
        let work = move || {
            while asked.recv().is_ok() {
                while asked.try_recv().is_ok() {} // what was copied meanwhile is there now
                if let Some(clip) = read_for(None) {
                    if tx.send(clip).is_err() {
                        break;
                    }
                    win.post(msg, 0, 0);
                }
            }
        };
        std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(work)?;
        Ok(Self { ask, read })
    }

    /// There is something new on the clipboard.
    pub fn ask(&self) {
        let _ = self.ask.send(());
    }

    /// What was read, the oldest first.
    pub fn take(&self) -> Option<Clip> {
        self.read.try_recv().ok()
    }
}

/// [`read`]; with no window, the thread has the clipboard open.
fn read_for(hwnd: Option<windows::Win32::Foundation::HWND>) -> Option<Clip> {
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    use windows::Win32::System::Ole::CF_DIB;
    let exclude = [
        format_id("ExcludeClipboardContentFromMonitorProcessing"),
        // What password managers said before Windows had that.
        format_id("Clipboard Viewer Ignore"),
    ];
    let history = format_id("CanIncludeInClipboardHistory");
    // The app that just copied may still hold the clipboard open for a moment.
    let mut opened = false;
    for _ in 0..3 {
        // SAFETY: a window of ours, or none.
        if unsafe { OpenClipboard(hwnd) }.is_ok() {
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
            if exclude
                .iter()
                .any(|f| IsClipboardFormatAvailable(*f).is_ok())
            {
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
                let s = text_of(&data_bytes(CF_UNICODETEXT.0 as u32, 16 << 20)?);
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
    set_all(win, &[(CF_DIB.0 as u32, dib)])
}

/// The picture on the clipboard (`CF_DIB` bytes), if it holds one: also beside a text, and
/// when it is nothing for a history ([`read`]).
pub fn get_dib(win: Win) -> Option<Vec<u8>> {
    use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
    use windows::Win32::System::Ole::CF_DIB;
    // SAFETY: a plain query.
    unsafe { IsClipboardFormatAvailable(CF_DIB.0 as u32) }.ok()?;
    open(Some(win.hwnd().raw())).ok()?;
    // SAFETY: the clipboard is open while it is read, and closed after.
    unsafe {
        let data = data_bytes(CF_DIB.0 as u32, 1 << 30);
        let _ = CloseClipboard();
        data
    }
}

/// The registered "Preferred DropEffect" format: a DWORD that tells a paste whether the files
/// were cut (`DROPEFFECT_MOVE`, 2) or copied (`DROPEFFECT_COPY`, 1).
/// <https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cfstr_preferreddropeffect>
fn drop_effect_format() -> u32 {
    let name = crate::wide("Preferred DropEffect");
    // SAFETY: NUL-terminated name.
    unsafe {
        windows::Win32::System::DataExchange::RegisterClipboardFormatW(windows::core::PCWSTR(
            name.as_ptr(),
        ))
    }
}

/// `CF_HDROP` bytes: a 20-byte `DROPFILES` header (`pFiles` = 20, `fWide` = 1), then each
/// path in UTF-16 with its NUL, then one more NUL (pure; unit tested).
/// <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/ns-shlobj_core-dropfiles>
fn hdrop_bytes(paths: &[std::path::PathBuf]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    b.extend_from_slice(&[0u8; 8]); // pt
    b.extend_from_slice(&0u32.to_le_bytes()); // fNC
    b.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for p in paths {
        for u in p.to_string_lossy().encode_utf16().chain([0]) {
            b.extend_from_slice(&u.to_le_bytes());
        }
    }
    b.extend_from_slice(&0u16.to_le_bytes());
    b
}

/// Paths from `CF_HDROP` bytes (wide or ANSI lists).
pub(crate) fn parse_hdrop(b: &[u8]) -> Vec<std::path::PathBuf> {
    let word = |at: usize| {
        b.get(at..at + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let (Some(start), Some(wide)) = (word(0), word(16)) else {
        return Vec::new();
    };
    let list = b.get(start as usize..).unwrap_or_default();
    let names: Vec<String> = if wide != 0 {
        let units: Vec<u16> = list
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        units
            .split(|&u| u == 0)
            .take_while(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    } else {
        list.split(|&c| c == 0)
            .take_while(|s| !s.is_empty())
            .map(|s| crate::codepage::decode(crate::codepage::ansi(), s))
            .collect()
    };
    names.into_iter().map(std::path::PathBuf::from).collect()
}

/// Puts files on the clipboard as File Explorer does (`CF_HDROP` and "Preferred DropEffect"),
/// so they paste into Explorer, mail and chat apps, or back into Files. `cut` marks them to be
/// moved by the paste.
/// <https://learn.microsoft.com/en-us/windows/win32/shell/clipboard#cf_hdrop>
pub fn set_files(win: Win, paths: &[std::path::PathBuf], cut: bool) -> crate::Result<()> {
    use windows::Win32::System::Ole::CF_HDROP;
    // MOVE, or COPY | LINK
    let effect = (if cut { 2u32 } else { 5u32 }).to_le_bytes();
    set_all(
        win,
        &[
            (CF_HDROP.0 as u32, &hdrop_bytes(paths)),
            (drop_effect_format(), &effect),
        ],
    )
}

/// Puts a picture's file on the clipboard, and the picture itself (`CF_DIB` bytes) for what
/// does not take files: a painting program, a text with pictures in it.
pub fn set_picture(win: Win, file: &std::path::Path, dib: &[u8]) -> crate::Result<()> {
    use windows::Win32::System::Ole::{CF_DIB, CF_HDROP};
    set_all(
        win,
        &[
            (CF_HDROP.0 as u32, &hdrop_bytes(&[file.to_path_buf()])),
            (drop_effect_format(), &5u32.to_le_bytes()),
            (CF_DIB.0 as u32, dib),
        ],
    )
}

/// Files on the clipboard (from Files, File Explorer or any app that copies files), and
/// whether they were cut. `None` when it holds no files.
pub fn get_files(win: Win) -> Option<(Vec<std::path::PathBuf>, bool)> {
    use windows::Win32::System::Memory::GlobalSize;
    use windows::Win32::System::Ole::CF_HDROP;
    // SAFETY: the clipboard is closed on every path; data blocks stay owned by the clipboard and
    // are read only while locked, within the size the system reports.
    unsafe {
        open(Some(win.hwnd().raw())).ok()?;
        let read = |format: u32| -> Option<Vec<u8>> {
            let h = GetClipboardData(format).ok()?;
            let mem = HGLOBAL(h.0);
            let n = GlobalSize(mem);
            let p = GlobalLock(mem) as *const u8;
            if p.is_null() {
                return None;
            }
            let v = core::slice::from_raw_parts(p, n).to_vec();
            let _ = GlobalUnlock(mem);
            Some(v)
        };
        let files = read(CF_HDROP.0 as u32).map(|b| parse_hdrop(&b));
        let effect = read(drop_effect_format()).and_then(|b| {
            b.get(..4)
                .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        });
        let _ = CloseClipboard();
        let files = files.filter(|f| !f.is_empty())?;
        // DROPEFFECT_MOVE without DROPEFFECT_COPY means cut.
        let cut = effect.is_some_and(|e| e & 2 != 0 && e & 1 == 0);
        Some((files, cut))
    }
}

#[cfg(test)]
mod file_tests {
    use super::{hdrop_bytes, parse_hdrop, text_of};
    use std::path::PathBuf;

    #[test]
    fn text_ends_at_its_nul_or_with_the_data() {
        let b = |t: &str| {
            t.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        assert_eq!(text_of(&b("Ümlaut 🙂\0rest")), "Ümlaut 🙂");
        assert_eq!(text_of(&b("no end")), "no end");
        assert_eq!(text_of(&[0x61, 0, 0x62]), "a");
        assert_eq!(text_of(&[0x00, 0xD8]), "\u{FFFD}");
        assert_eq!(text_of(&[]), "");
    }

    #[test]
    fn hdrop_round_trips() {
        let paths = vec![
            PathBuf::from(r"C:\Users\a\Résumé.docx"),
            PathBuf::from(r"D:\Games"),
        ];
        let b = hdrop_bytes(&paths);
        assert_eq!(&b[..4], &20u32.to_le_bytes());
        assert_eq!(parse_hdrop(&b), paths);
        // A trailing double NUL ends the list.
        assert_eq!(&b[b.len() - 4..], &[0, 0, 0, 0]);
    }

    #[test]
    fn ansi_lists_parse() {
        let mut b = vec![20, 0, 0, 0];
        b.extend_from_slice(&[0; 12]); // pt, fNC
        b.extend_from_slice(&0u32.to_le_bytes()); // fWide = 0
        b.extend_from_slice(br"C:\a.txt");
        b.push(0);
        b.extend_from_slice(br"C:\b.txt");
        b.extend_from_slice(&[0, 0]);
        assert_eq!(
            parse_hdrop(&b),
            [PathBuf::from(r"C:\a.txt"), PathBuf::from(r"C:\b.txt")]
        );
    }

    #[test]
    fn short_or_empty_data_is_no_files() {
        assert!(parse_hdrop(&[1, 2, 3]).is_empty());
        assert!(parse_hdrop(&hdrop_bytes(&[])).is_empty());
    }
}
