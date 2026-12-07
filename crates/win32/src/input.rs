//! Synthesized keyboard input for the shell's own actions (pasting a clipboard history item
//! into the window the user came from).
//! <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput>

use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL,
};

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
