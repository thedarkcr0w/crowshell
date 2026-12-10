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
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING,
    SWP_NOSIZE, SWP_NOZORDER, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindowAsync, WS_EX_LAYERED, WS_EX_TOPMOST, WindowFromPoint,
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

/// Hides the window. Does not wait for it; [`Hwnd::show_restored`] brings it back. False when
/// it may not be hidden (one that runs as an administrator).
pub fn hide(h: Hwnd) -> bool {
    // SAFETY: validated handle; the call only posts the request.
    unsafe { ShowWindowAsync(h.raw(), SW_HIDE) }.as_bool()
}

/// Shows a window that [`hide`] hid, as it was: its place, its size, and which windows it is
/// in front of. Does not wait for it, and takes the focus from none.
pub fn show_again(h: Hwnd) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW;
    // SAFETY: validated handle; visibility only.
    unsafe {
        SetWindowPos(
            h.raw(),
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOOWNERZORDER
                | SWP_NOACTIVATE
                | SWP_SHOWWINDOW
                | SWP_ASYNCWINDOWPOS,
        )
    }
    .is_ok()
}

/// Puts a window right behind another one, without the focus and without waiting.
pub fn put_behind(h: Hwnd, front: Hwnd) {
    // SAFETY: validated handles; z-order only.
    let _ = unsafe {
        SetWindowPos(
            h.raw(),
            Some(front.raw()),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    };
}

/// The window that a dialog, or a window of its, belongs to; itself for one that belongs to
/// none.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getancestor>
pub fn root_owner(h: Hwnd) -> Hwnd {
    use windows::Win32::UI::WindowsAndMessaging::GA_ROOTOWNER;
    // SAFETY: a plain query; null for a stale handle.
    let r = Hwnd::from_raw(unsafe { GetAncestor(h.raw(), GA_ROOTOWNER) });
    if r.is_null() { h } else { r }
}

/// A menu, a tooltip, a shadow: it goes by itself in a moment, and must not come back.
pub fn is_passing(h: Hwnd) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::WS_EX_TRANSPARENT;
    const CLASSES: [&str; 5] = [
        "#32768",
        "tooltips_class32",
        "SysShadow",
        "ComboLBox",
        "MSCTFIME UI",
    ];
    ex_style(h) & WS_EX_TRANSPARENT.0 != 0 || CLASSES.contains(&h.class_name().as_str())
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

    /// On a window of its own, which shows nothing, on another thread.
    #[test]
    #[ignore = "makes a window"]
    fn a_hidden_window_comes_back() {
        use crate::{Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};
        struct Nothing;
        impl WindowHandler for Nothing {
            fn on_message(&mut self, _: Win, _: Msg) -> Option<isize> {
                None
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            let class = WindowClass::register("CrowShell.HideTest").unwrap();
            let opts = WindowOptions {
                title: "hide test".into(),
                kind: WindowKind::Overlay,
                width_dips: 1.0,
                height_dips: 1.0,
                no_redirection_bitmap: false,
            };
            let w = Window::create(&class, &opts, Box::new(Nothing)).unwrap();
            w.show();
            tx.send(w.win().hwnd()).unwrap();
            crate::msg::run_message_loop();
            drop(w);
        });
        let h = rx.recv().unwrap();
        let until = |want: bool| {
            (0..100).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                h.is_visible() == want
            })
        };
        assert!(h.is_visible() && hide(h) && until(false));
        assert!(show_again(h) && until(true));
        // A hide that has not happened yet, and then a show: shown.
        for _ in 0..20 {
            assert!(hide(h) && show_again(h));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(h.is_visible());
        assert!(show_again(h) && hide(h) && until(false));
        assert_eq!(root_owner(h), h);
        // WM_QUIT ends its thread's loop.
        h.post(windows::Win32::UI::WindowsAndMessaging::WM_CLOSE, 0, 0);
        drop(t);
    }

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
