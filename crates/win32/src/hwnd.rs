//! A copyable reference to any window, including windows of other processes.
//!
//! An `Hwnd` does not own the window. Win32 validates window handles on every call, so using
//! a stale `Hwnd` is safe at the Rust level: calls fail or return empty values. Handles can be
//! recycled after a window is destroyed, so long-lived references must be dropped when
//! `EVENT_OBJECT_DESTROY` arrives.

use windows::Win32::Foundation::HWND;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetClassNameW, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW, SC_CLOSE,
    SW_MINIMIZE, SW_RESTORE, SetForegroundWindow, ShowWindowAsync, WM_SYSCOMMAND,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Hwnd(isize);

impl Hwnd {
    pub fn from_raw(h: HWND) -> Self {
        Self(h.0 as isize)
    }

    /// One that another program wrote down (a screen saver's `/p <window>`).
    pub fn from_isize(h: isize) -> Self {
        Self::from_raw(HWND(h as *mut core::ffi::c_void))
    }

    /// The raw handle, for crates that make their own reviewed FFI calls (`crow-render`).
    pub fn raw(self) -> HWND {
        HWND(self.0 as *mut core::ffi::c_void)
    }

    /// The handle as a message parameter; [`Hwnd::from_param`] is the way back.
    pub fn to_param(self) -> usize {
        self.0 as usize
    }

    /// `None` for 0.
    pub fn from_param(v: usize) -> Option<Self> {
        (v != 0).then_some(Self(v as isize))
    }

    pub fn is_null(self) -> bool {
        self.0 == 0
    }

    pub fn is_window(self) -> bool {
        // SAFETY: IsWindow accepts any value, including stale or null handles.
        unsafe { IsWindow(Some(self.raw())).as_bool() }
    }

    pub fn is_visible(self) -> bool {
        // SAFETY: validated by the window manager; stale handles return FALSE.
        unsafe { IsWindowVisible(self.raw()).as_bool() }
    }

    pub fn is_maximized(self) -> bool {
        // SAFETY: a plain query; stale handles report false.
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsZoomed(self.raw()).as_bool() }
    }

    pub fn is_minimized(self) -> bool {
        // SAFETY: as above.
        unsafe { IsIconic(self.raw()).as_bool() }
    }

    /// The window has not answered messages for a while (Task Manager's "Not responding";
    /// Microsoft Learn: `IsHungAppWindow`). Never blocks.
    pub fn is_hung(self) -> bool {
        // SAFETY: a plain query on a window handle; a stale one reports not hung.
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow(self.raw()).as_bool() }
    }

    /// Window text. For windows of other processes this reads the text the window manager
    /// stores and does not send `WM_GETTEXT`, so a hung target cannot block the caller. No more
    /// than anyone reads: laying out 30,000 characters in every frame would hold the dock up.
    pub fn title(self) -> String {
        const MOST: i32 = 1024;
        // SAFETY: as above; a stale handle returns 0.
        let len = unsafe { GetWindowTextLengthW(self.raw()) };
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len.min(MOST) as usize + 1];
        // SAFETY: the buffer length is passed by the binding from the slice.
        let n = unsafe { GetWindowTextW(self.raw(), &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// The window's class name (empty for a stale handle).
    pub fn class_name(self) -> String {
        let mut buf = [0u16; 256];
        // SAFETY: the binding passes the buffer length; a stale handle returns 0.
        let n = unsafe { GetClassNameW(self.raw(), &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// Owning process ID, or `None` for a stale handle.
    pub fn process_id(self) -> Option<u32> {
        let mut pid = 0u32;
        // SAFETY: `pid` outlives the call; a stale handle returns thread id 0.
        let tid = unsafe { GetWindowThreadProcessId(self.raw(), Some(&mut pid)) };
        (tid != 0).then_some(pid)
    }

    /// Restores (if minimized) and activates the window. Windows only allows this when the
    /// calling process is allowed to set the foreground (for example, it received the last
    /// input event). Returns whether activation was granted.
    ///
    /// The restore is asynchronous (`ShowWindowAsync`), so a hung window cannot block us.
    pub fn activate(self) -> bool {
        if self.is_minimized() {
            // SAFETY: validated handle; the return value only says whether it was posted.
            let _ = unsafe { ShowWindowAsync(self.raw(), SW_RESTORE) };
        }
        // SAFETY: validated handle; failure is reported through the BOOL.
        unsafe { SetForegroundWindow(self.for_keys().raw()).as_bool() }
    }

    /// Whether the window has a title bar (`WS_CAPTION`): a main window rather than a helper.
    pub fn has_caption(self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::WS_CAPTION;
        self.style().contains(WS_CAPTION)
    }

    fn style(self) -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW, WINDOW_STYLE};
        // SAFETY: reads a window field; a stale handle returns 0.
        WINDOW_STYLE(unsafe { GetWindowLongPtrW(self.raw(), GWL_STYLE) } as u32)
    }

    /// Whether the window may have another size (`WS_THICKFRAME`): not a dialog or an
    /// installer, which would look broken as half of the screen.
    pub fn can_resize(self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::WS_THICKFRAME;
        self.style().contains(WS_THICKFRAME)
    }

    /// Whether the window may fill the screen (`WS_MAXIMIZEBOX`).
    pub fn can_maximize(self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::WS_MAXIMIZEBOX;
        self.style().contains(WS_MAXIMIZEBOX)
    }

    /// What of the window has the keyboard when the window has it: the question it asks
    /// (a modal dialog), as it takes no keys itself meanwhile.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getlastactivepopup>
    fn for_keys(self) -> Self {
        use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
        use windows::Win32::UI::WindowsAndMessaging::GetLastActivePopup;
        // SAFETY: plain queries; a stale handle is no enabled window.
        unsafe {
            if IsWindowEnabled(self.raw()).as_bool() {
                return self;
            }
            let last = GetLastActivePopup(self.raw());
            match !last.is_invalid() && IsWindowEnabled(last).as_bool() {
                true => Self::from_raw(last),
                false => self,
            }
        }
    }

    /// Shows a hidden window (for example a tray app's main window) and restores it, without
    /// waiting for it.
    pub fn show_restored(self) {
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;
        // SAFETY: validated handle; the calls only post the requests.
        unsafe {
            let _ = ShowWindowAsync(self.raw(), SW_SHOW);
            let _ = ShowWindowAsync(self.raw(), SW_RESTORE);
        }
    }

    /// Restores a minimized window to how it was (maximized stays maximized) without waiting
    /// for it (`ShowWindowAsync`, `SW_RESTORE`).
    pub fn restore(self) {
        // SAFETY: validated handle; the return value only says whether it was posted.
        let _ = unsafe { ShowWindowAsync(self.raw(), SW_RESTORE) };
    }

    /// [`Hwnd::restore`], without bringing the window to the front (`SW_SHOWNOACTIVATE`).
    pub fn restore_behind(self) {
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE;
        // SAFETY: validated handle; the return value only says whether it was posted.
        let _ = unsafe { ShowWindowAsync(self.raw(), SW_SHOWNOACTIVATE) };
    }

    /// Where the window is when it is neither minimized nor maximized, and whether it would
    /// be maximized when restored.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowplacement>
    pub fn restored_rect(self) -> Option<(crate::PxRect, bool)> {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowPlacement, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
        };
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: `wp` has its length set and outlives the call; a stale handle fails.
        unsafe { GetWindowPlacement(self.raw(), &mut wp) }.ok()?;
        // Workspace coordinates: moved by what is reserved at the top and left of its display.
        let origin = crate::monitor::of_window(self).map_or((0, 0), |m| {
            (m.work.left - m.monitor.left, m.work.top - m.monitor.top)
        });
        let r = wp.rcNormalPosition;
        let rect = crate::PxRect {
            left: r.left + origin.0,
            top: r.top + origin.1,
            right: r.right + origin.0,
            bottom: r.bottom + origin.1,
        };
        Some((rect, wp.flags.contains(WPF_RESTORETOMAXIMIZED)))
    }

    /// Maximizes the window without waiting for it (`ShowWindowAsync`, `SW_MAXIMIZE`).
    pub fn maximize(self) {
        use windows::Win32::UI::WindowsAndMessaging::SW_MAXIMIZE;
        // SAFETY: validated handle; the return value only says whether it was posted.
        let _ = unsafe { ShowWindowAsync(self.raw(), SW_MAXIMIZE) };
    }

    /// The window rectangle in virtual-screen pixels (with any invisible resize borders).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowrect>
    pub fn rect(self) -> Option<crate::PxRect> {
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut r = windows::Win32::Foundation::RECT::default();
        // SAFETY: `r` outlives the call; a stale handle fails.
        unsafe { GetWindowRect(self.raw(), &mut r) }.ok()?;
        Some(crate::PxRect::from(r))
    }

    /// Moves and sizes the window to `r` without activating it or changing its z-order, and
    /// without waiting for it (`SWP_ASYNCWINDOWPOS`: a hung window cannot block us).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos>
    pub fn move_to(self, r: crate::PxRect) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
        };
        // SAFETY: validated handle; plain values.
        let _ = unsafe {
            SetWindowPos(
                self.raw(),
                None,
                r.left,
                r.top,
                r.width(),
                r.height(),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
        };
    }

    /// Minimizes the window without waiting for it (`ShowWindowAsync`). False where it can't
    /// be (the window of a program that runs as an administrator).
    pub fn minimize(self) -> bool {
        // SAFETY: validated handle; the return value only says whether it was posted.
        unsafe { ShowWindowAsync(self.raw(), SW_MINIMIZE) }.as_bool()
    }

    /// Asks the window to close, as its title-bar Close command would (`WM_SYSCOMMAND` /
    /// `SC_CLOSE`, posted). The application may still ask to save, or refuse.
    pub fn request_close(self) {
        // SAFETY: posting copies the values; no pointers are transferred.
        let _ = unsafe {
            PostMessageW(
                Some(self.raw()),
                WM_SYSCOMMAND,
                WPARAM(SC_CLOSE as usize),
                LPARAM(0),
            )
        };
    }

    /// Whether the window may be minimized (`WS_MINIMIZEBOX`).
    pub fn can_minimize(self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::WS_MINIMIZEBOX;
        self.style().contains(WS_MINIMIZEBOX)
    }

    /// Starts moving the window by the keyboard, as its menu's Move does (`WM_SYSCOMMAND` /
    /// `SC_MOVE`, posted): the arrow keys move it, Enter puts it there. With `size`, its Size
    /// (`SC_SIZE`). The window should be in front.
    /// <https://learn.microsoft.com/en-us/windows/win32/menurc/wm-syscommand>
    pub fn start_moving(self, size: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{SC_MOVE, SC_SIZE};
        let sc = if size { SC_SIZE } else { SC_MOVE };
        // SAFETY: posting copies the values; no pointers are transferred.
        let _ = unsafe {
            PostMessageW(
                Some(self.raw()),
                WM_SYSCOMMAND,
                WPARAM(sc as usize),
                LPARAM(0),
            )
        };
    }

    /// Lets the window's process come to the front, when this one may (right after a click on
    /// one of ours).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-allowsetforegroundwindow>
    pub fn allow_foreground(self) {
        use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
        if let Some(pid) = self.process_id() {
            // SAFETY: a plain value; refused harmlessly when we may not.
            let _ = unsafe { AllowSetForegroundWindow(pid) };
        }
    }

    /// Posts a message to the window (any process's), without waiting.
    /// Sends `msg` and waits at most `ms` for the answer; `None` when there is none in time.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendmessagetimeoutw>
    pub fn ask(self, msg: u32, ms: u32) -> Option<isize> {
        use windows::Win32::UI::WindowsAndMessaging::{SMTO_NORMAL, SendMessageTimeoutW};
        let mut answer = 0usize;
        // SAFETY: no pointers are passed with the message; `answer` outlives the call.
        let r = unsafe {
            SendMessageTimeoutW(
                self.raw(),
                msg,
                WPARAM(0),
                LPARAM(0),
                SMTO_NORMAL,
                ms,
                Some(&mut answer),
            )
        };
        (r.0 != 0).then_some(answer as isize)
    }

    pub fn post(self, msg: u32, wparam: usize, lparam: isize) -> bool {
        // SAFETY: posting copies the values; the handle is validated by the system.
        unsafe { PostMessageW(Some(self.raw()), msg, WPARAM(wparam), LPARAM(lparam)) }.is_ok()
    }

    /// The first top-level window of a window class, for example to detect a second
    /// instance of our own program.
    pub fn find_by_class(class: &str) -> Option<Hwnd> {
        let class = crate::wide(class);
        // SAFETY: the class name is NUL-terminated and outlives the call; null title matches any.
        let h = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }.ok()?;
        let h = Hwnd::from_raw(h);
        (!h.is_null()).then_some(h)
    }
}

/// Lets whatever is started now come to the front, when this process may (right after a click
/// on one of our windows).
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-allowsetforegroundwindow>
pub(crate) fn allow_any_foreground() {
    use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    // SAFETY: a plain value; refused harmlessly when we may not.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// The current foreground window, if any (none while the secure desktop is shown, for example).
pub fn foreground() -> Option<Hwnd> {
    // SAFETY: no arguments; may return null.
    let h = Hwnd::from_raw(unsafe { GetForegroundWindow() });
    (!h.is_null()).then_some(h)
}
