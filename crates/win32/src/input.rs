//! Synthesized keyboard input for the shell's own actions (pasting a clipboard history item
//! into the window the user came from).
//! <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput>

use std::time::Duration;

use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, LASTINPUTINFO, SendInput, VIRTUAL_KEY, VK_CONTROL,
};

/// How long nothing was typed or moved in this session.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastinputinfo>
pub fn idle() -> Option<Duration> {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: a local structure with its size set.
    if !unsafe { GetLastInputInfo(&mut last) }.as_bool() {
        return None;
    }
    // SAFETY: no arguments.
    let now = unsafe { GetTickCount() };
    Some(Duration::from_millis(u64::from(
        now.wrapping_sub(last.dwTime),
    )))
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Ctrl+V to the foreground window. Input into an elevated window from a normal process is
/// dropped by Windows (UIPI); nothing here works around that.
pub fn send_paste() {
    let v = VIRTUAL_KEY(u16::from(b'V'));
    let keys = [
        key(VK_CONTROL, false),
        key(v, false),
        key(v, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: a slice of complete INPUT records.
    unsafe {
        SendInput(&keys, size_of::<INPUT>() as i32);
    }
}

/// How long a caret shows and hides; `None` when the user wants one that does not blink.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getcaretblinktime>
pub fn caret_blink() -> Option<u32> {
    // SAFETY: a plain query; 0 on failure, INFINITE for no blinking.
    let ms = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime() };
    (ms > 0 && ms < u32::MAX).then_some(ms)
}

/// The shapes of the mouse pointer CrowShell's own windows use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pointer {
    Arrow,
    /// Over text.
    Text,
    /// Over a corner that resizes: the upper left or lower right one, and the other two.
    Corner,
    OtherCorner,
    /// Over what can be moved.
    Move,
    /// None at all.
    Hidden,
}

/// Shows a pointer shape; call on `WM_SETCURSOR` in the client area and answer it with 1.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setcursor>
pub fn set_pointer(p: Pointer) {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDC_ARROW, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENWSE, LoadCursorW, SetCursor,
    };
    let id = match p {
        Pointer::Arrow => IDC_ARROW,
        Pointer::Text => IDC_IBEAM,
        Pointer::Corner => IDC_SIZENWSE,
        Pointer::OtherCorner => IDC_SIZENESW,
        Pointer::Move => IDC_SIZEALL,
        Pointer::Hidden => {
            // SAFETY: no pointer is shown over this window, until another is set.
            unsafe { SetCursor(None) };
            return;
        }
    };
    // SAFETY: predefined system cursors, which are shared and never destroyed.
    unsafe {
        if let Ok(c) = LoadCursorW(None, id) {
            SetCursor(Some(c));
        }
    }
}

/// Types `text` into the foreground window as Unicode characters (`KEYEVENTF_UNICODE`, one
/// press and release per UTF-16 unit), for the emoji picker.
pub fn send_text(text: &str) {
    let mut keys = Vec::new();
    for unit in text.encode_utf16() {
        for up in [false, true] {
            keys.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: if up {
                            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                        } else {
                            KEYEVENTF_UNICODE
                        },
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
    }
    if keys.is_empty() {
        return;
    }
    // SAFETY: a slice of complete INPUT records.
    unsafe {
        SendInput(&keys, size_of::<INPUT>() as i32);
    }
}
