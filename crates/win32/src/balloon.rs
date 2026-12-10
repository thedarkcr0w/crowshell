//! A message at an icon of ours in the notification area, which Windows (or the dock, where
//! there is no Explorer) shows as a notification. The icon goes with it.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shell_notifyiconw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-notifyicondataw>

use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_USER, NIM_ADD, NIM_DELETE, NIN_BALLOONHIDE,
    NIN_BALLOONTIMEOUT, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{LoadIconW, WM_LBUTTONUP};
use windows::core::PCWSTR;

use crate::Win;

/// What happened to a balloon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    /// It or its icon was clicked.
    Clicked,
    /// It went away by itself, or was sent away.
    Gone,
}

/// Reads the message a balloon sends its window (its `lparam`).
pub fn answer(lparam: isize) -> Option<Answer> {
    match lparam as u32 {
        NIN_BALLOONUSERCLICK | WM_LBUTTONUP => Some(Answer::Clicked),
        NIN_BALLOONTIMEOUT | NIN_BALLOONHIDE => Some(Answer::Gone),
        _ => None,
    }
}

/// On screen until it is dropped.
pub struct Balloon {
    data: Box<NOTIFYICONDATAW>,
}

fn put(to: &mut [u16], text: &str) {
    let room = to.len() - 1;
    let mut n = 0;
    for c in text.chars() {
        if n + c.len_utf16() > room {
            break;
        }
        n += c.encode_utf16(&mut to[n..]).len();
    }
}

impl Balloon {
    /// Shows one with the program's own icon; `msg` is posted to `win` about it ([`answer`]).
    pub fn show(win: Win, msg: u32, title: &str, text: &str) -> crate::Result<Self> {
        let mut data = Box::new(NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: win.hwnd().raw(),
            uID: 1,
            uFlags: NIF_ICON | NIF_INFO | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: msg,
            dwInfoFlags: NIIF_USER,
            ..Default::default()
        });
        // SAFETY: the running program's module; its icon is resource 1 (build/resources.rs)
        // and shared. Without one the icon is blank.
        unsafe {
            if let Ok(h) = GetModuleHandleW(PCWSTR::null()) {
                let id = PCWSTR(core::ptr::without_provenance(1));
                data.hIcon = LoadIconW(Some(h.into()), id).unwrap_or_default();
            }
        }
        put(&mut data.szTip, title);
        put(&mut data.szInfoTitle, title);
        put(&mut data.szInfo, text);
        // SAFETY: a complete NOTIFYICONDATAW for a window of ours, which is copied.
        unsafe { Shell_NotifyIconW(NIM_ADD, &*data) }.ok()?;
        Ok(Self { data })
    }
}

impl Drop for Balloon {
    fn drop(&mut self) {
        // SAFETY: the icon added above, by its window and number.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &*self.data) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_cut_between_characters() {
        let mut to = [0u16; 4];
        put(&mut to, "ab\u{1F600}c");
        assert_eq!(to, [97, 98, 0, 0]);
        let mut to = [0u16; 4];
        put(&mut to, "abcdef");
        assert_eq!(to, [97, 98, 99, 0]);
    }
}
