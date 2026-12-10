//! What can be done to other programs' windows with documented calls, and undone again: kept
//! on top, see-through, hidden, or only their title bar shown. Windows that run as an
//! administrator refuse all of it.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setlayeredwindowattributes>
//! - <https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#layered-windows>

use windows::Win32::Foundation::{COLORREF, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GWL_EXSTYLE, GetAncestor, GetLayeredWindowAttributes, GetWindowLongPtrW,
    HWND_NOTOPMOST, HWND_TOPMOST, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, SW_HIDE,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, WS_EX_LAYERED,
    WS_EX_TOPMOST, WindowFromPoint,
};

use crate::{Hwnd, PxRect, dpi};

/// How high the part of a window that counts as its title bar is, in DIPs. Asking the window
/// would mean waiting for it.
const TITLE: f32 = 36.0;

fn ex_style(h: Hwnd) -> u32 {
    // SAFETY: reads a window field; a stale handle gives 0.
    unsafe { GetWindowLongPtrW(h.raw(), GWL_EXSTYLE) as u32 }
}

/// Whether the window stays in front of others.
pub fn is_on_top(h: Hwnd) -> bool {
    ex_style(h) & WS_EX_TOPMOST.0 != 0
}

/// Keeps the window in front of others, or no longer. Does not wait for it.
pub fn set_on_top(h: Hwnd, on: bool) {
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    // SAFETY: validated handle; z-order only.
    let _ = unsafe {
        SetWindowPos(
            h.raw(),
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    };
}

/// Moves and sizes a window without asking it what size it likes (`SWP_NOSENDCHANGING`), so
/// it may be as low as its title bar. Does not wait for it.
pub fn force_rect(h: Hwnd, r: PxRect) {
    // SAFETY: validated handle; plain values.
    let _ = unsafe {
        SetWindowPos(
            h.raw(),
            None,
            r.left,
            r.top,
            r.width(),
            r.height(),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_ASYNCWINDOWPOS,
        )
    };
}

/// Hides the window. Does not wait for it; [`Hwnd::show_restored`] brings it back.
pub fn hide(h: Hwnd) {
    // SAFETY: validated handle; the call only posts the request.
    let _ = unsafe { ShowWindowAsync(h.raw(), SW_HIDE) };
}

/// The bottom of the title bar of a window at `frame`, for a display of `dpi`.
pub fn title_bottom(frame: PxRect, dpi: u32) -> i32 {
    frame.top + dpi::to_px(TITLE, dpi)
}

/// The top-level window whose title bar is at a point of the screen. Asks no window, so it
/// is good enough for a hook: the title bar is taken to be the window's top.
pub fn titled_at(x: i32, y: i32) -> Option<Hwnd> {
    // SAFETY: plain queries; a null window is handled.
    let h = unsafe {
        let h = WindowFromPoint(POINT { x, y });
        Hwnd::from_raw(GetAncestor(h, GA_ROOT))
    };
    if h.is_null() || !h.has_caption() || h.process_id() == Some(std::process::id()) {
        return None;
    }
    let frame = crate::dwm::frame_bounds(h)?;
    // SAFETY: a plain query; 0 for a stale handle.
    let d = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(h.raw()) };
    let d = if d == 0 { dpi::BASE_DPI } else { d };
    (y >= frame.top && y < title_bottom(frame, d)).then_some(h)
}

/// Makes the window see-through (255 is not at all). `false` when it is one that draws its
/// own transparency, which would be lost. **Waits for the window**: on a worker thread.
pub fn set_opacity(h: Hwnd, alpha: u8) -> bool {
    let style = ex_style(h);
    if style & WS_EX_LAYERED.0 != 0 {
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        let mut before = 0u8;
        // SAFETY: the out-parameters outlive the call.
        let ok = unsafe {
            GetLayeredWindowAttributes(h.raw(), None, Some(&mut before), Some(&mut flags))
        };
        if ok.is_err() {
            return false;
        }
    } else {
        // SAFETY: another window's style, as documented for making it layered.
        unsafe { SetWindowLongPtrW(h.raw(), GWL_EXSTYLE, (style | WS_EX_LAYERED.0) as isize) };
    }
    // SAFETY: plain values; fails on a window that refuses.
    unsafe { SetLayeredWindowAttributes(h.raw(), COLORREF(0), alpha, LWA_ALPHA) }.is_ok()
}

/// Whether the window is a layered one now, by itself or by [`set_opacity`].
pub fn is_layered(h: Hwnd) -> bool {
    ex_style(h) & WS_EX_LAYERED.0 != 0
}

/// Undoes [`set_opacity`]; `plain` when the window was not layered before. **Waits for the
/// window**: on a worker thread.
pub fn clear_opacity(h: Hwnd, plain: bool) {
    set_opacity(h, 255);
    if plain {
        let style = ex_style(h);
        // SAFETY: as in `set_opacity`.
        unsafe { SetWindowLongPtrW(h.raw(), GWL_EXSTYLE, (style & !WS_EX_LAYERED.0) as isize) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_bar_is_the_top_of_a_window() {
        let frame = PxRect {
            left: 100,
            top: 50,
            right: 900,
            bottom: 700,
        };
        assert_eq!(title_bottom(frame, 96), 86);
        assert_eq!(title_bottom(frame, 192), 122);
    }
}
