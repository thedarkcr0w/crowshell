//! The mouse pointer's shape over our own windows.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/menurc/wm-setcursor>
//! - <https://learn.microsoft.com/en-us/windows/win32/menurc/about-cursors>

use windows::Win32::UI::WindowsAndMessaging::{
    IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS,
    IDC_SIZENWSE, IDC_SIZEWE, LoadCursorW, SetCursor,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Cursor {
    #[default]
    Arrow,
    Text,
    Hand,
    Cross,
    Move,
    /// Left and right.
    Horizontal,
    /// Up and down.
    Vertical,
    /// Top left to bottom right.
    Falling,
    /// Bottom left to top right.
    Rising,
    No,
    /// None at all (a film in full screen, while the mouse rests).
    Hidden,
}

/// Shows a pointer, until the next `WM_SETCURSOR` (which a window answers with this).
pub fn set(c: Cursor) {
    let id = match c {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Text => IDC_IBEAM,
        Cursor::Hand => IDC_HAND,
        Cursor::Cross => IDC_CROSS,
        Cursor::Move => IDC_SIZEALL,
        Cursor::Horizontal => IDC_SIZEWE,
        Cursor::Vertical => IDC_SIZENS,
        Cursor::Falling => IDC_SIZENWSE,
        Cursor::Rising => IDC_SIZENESW,
        Cursor::No => IDC_NO,
        Cursor::Hidden => {
            // SAFETY: no cursor: nothing to load or keep.
            unsafe { SetCursor(None) };
            return;
        }
    };
    // SAFETY: predefined system cursors need no module and are never destroyed.
    unsafe {
        if let Ok(h) = LoadCursorW(None, id) {
            SetCursor(Some(h));
        }
    }
}
