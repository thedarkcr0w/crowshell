//! Window messages and the thread message loop.

use core::cell::Cell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::WAIT_TIMEOUT;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, MWMO_INPUTAVAILABLE, MWMO_NONE,
    MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_QS_SENDMESSAGE, PM_REMOVE, PeekMessageW,
    PostQuitMessage, QS_ALLINPUT, QS_SENDMESSAGE, TranslateMessage, WM_QUIT, WaitMessage,
};

pub use windows::Win32::UI::Controls::WM_MOUSELEAVE;
pub use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_APPS, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F5, VK_F10, VK_HOME,
    VK_INSERT, VK_LBUTTON, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RBUTTON, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_TAB, VK_UP,
};

/// Whether a key (for example [`VK_CONTROL`]) is down for the message being handled
/// (`GetKeyState`: the state as of that message, not the hardware's now).
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getkeystate>
pub fn key_down(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    // SAFETY: a plain query with no pointers.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(vk.0 as i32) < 0 }
}
/// Whether a key is down now, whatever window has the keyboard.
pub fn key_held(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    // SAFETY: a plain query with no pointers.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk.0 as i32) < 0 }
}

/// For tests that post keys to a window: this thread takes a key as held, or not, when it
/// asks [`key_down`]. Only the calling thread's table of keys changes; no other program and
/// no other thread is told anything.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setkeyboardstate>
pub fn pretend_key(vk: u16, down: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardState, SetKeyboardState};
    let mut keys = [0u8; 256];
    // SAFETY: the array has the 256 bytes both functions read or write.
    unsafe {
        if GetKeyboardState(&mut keys).is_err() {
            return;
        }
        keys[usize::from(vk & 0xFF)] = if down { 0x80 } else { 0 };
        let _ = SetKeyboardState(&keys);
    }
}

/// Whether a key that stays on ([`CAPS_LOCK`], [`NUM_LOCK`]) is on.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getkeystate>
pub fn key_on(vk: u16) -> bool {
    // SAFETY: a plain query with no pointers.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(i32::from(vk)) & 1 != 0 }
}

pub const CAPS_LOCK: u16 = 0x14;
pub const NUM_LOCK: u16 = 0x90;

pub use windows::Win32::UI::WindowsAndMessaging::{
    PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR,
    WM_CLOSE, WM_CREATE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_HOTKEY,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_SIZE, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_TIMECHANGE, WM_TIMER, WM_WINDOWPOSCHANGED,
    WM_XBUTTONUP,
};
pub use windows::Win32::UI::WindowsAndMessaging::{
    WM_ACTIVATEAPP, WM_CAPTURECHANGED, WM_CONTEXTMENU, WM_DEVICECHANGE, WM_DROPFILES,
    WM_ENDSESSION, WM_GETMINMAXINFO, WM_KEYUP, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOVE,
    WM_MOVING, WM_POINTERDOWN, WM_POINTERUP, WM_QUERYENDSESSION, WM_SETCURSOR, WM_SIZING,
    WM_SYSKEYUP,
};
pub use windows::Win32::UI::WindowsAndMessaging::{
    WM_KILLFOCUS, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
    WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_RBUTTONDOWN, WM_SETFOCUS, WM_SYSCHAR,
};

/// `WM_NCHITTEST` results.
pub const HTCLIENT: isize = 1;
pub const HTCAPTION: isize = 2;
pub const HTMINBUTTON: isize = 8;
pub const HTMAXBUTTON: isize = 9;
pub const HTTOP: isize = 12;
pub const HTTOPLEFT: isize = 13;
pub const HTTOPRIGHT: isize = 14;
pub const HTCLOSE: isize = 20;
/// `wparam` of `WM_SIZE` when the window was minimized.
/// <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-size>
pub const SIZE_MINIMIZED: usize = 1;
/// `WM_SYSCOMMAND` commands.
pub const SC_MINIMIZE: usize = 0xF020;
pub const SC_MAXIMIZE: usize = 0xF030;
pub const SC_RESTORE: usize = 0xF120;
/// The window's Close: Alt+F4, or another program closing it as its title bar would.
pub const SC_CLOSE: usize = 0xF060;
/// Windows wants to start the screen saver.
pub const SC_SCREENSAVE: usize = 0xF140;

/// `WM_SYSCOMMAND` command that opens the Start menu when passed to `DefWindowProcW`
/// (Microsoft Learn: `WM_SYSCOMMAND`, `SC_TASKLIST`).
pub const SC_TASKLIST: usize = windows::Win32::UI::WindowsAndMessaging::SC_TASKLIST as usize;

/// `wparam` of `WM_SETTINGCHANGE` when the desktop wallpaper changed.
pub const SPI_SETDESKWALLPAPER: usize =
    windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER.0 as usize;

/// One window message, as delivered to a [`crate::WindowHandler`].
#[derive(Clone, Copy, Debug)]
pub struct Msg {
    pub id: u32,
    pub wparam: usize,
    pub lparam: isize,
}

impl Msg {
    /// A `WM_CLOSE`, or a `WM_SYSCOMMAND` `SC_CLOSE` (Alt+F4, the window menu's Close).
    /// <https://learn.microsoft.com/en-us/windows/win32/menurc/wm-syscommand>
    pub fn is_close(&self) -> bool {
        self.id == WM_CLOSE || (self.id == WM_SYSCOMMAND && self.wparam & 0xFFF0 == SC_CLOSE)
    }

    /// Client-area cursor position (physical pixels) for mouse messages.
    pub fn point(&self) -> (i32, i32) {
        let x = (self.lparam & 0xFFFF) as u16 as i16 as i32;
        let y = ((self.lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
        (x, y)
    }

    /// Of `WM_KEYDOWN`: the key was down before, and is held.
    /// <https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-keydown>
    pub fn repeated(&self) -> bool {
        self.lparam & (1 << 30) != 0
    }

    /// Wheel delta for `WM_MOUSEWHEEL`, in multiples of 120 per notch.
    pub fn wheel_delta(&self) -> i32 {
        ((self.wparam >> 16) & 0xFFFF) as u16 as i16 as i32
    }

    /// Answers a `WM_GETMINMAXINFO`: the window (frame included) gets no smaller than this.
    /// <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-getminmaxinfo>
    pub fn set_min_size(&self, w: i32, h: i32) {
        use windows::Win32::UI::WindowsAndMessaging::MINMAXINFO;
        if self.id != WM_GETMINMAXINFO || self.lparam == 0 {
            return;
        }
        // SAFETY: for WM_GETMINMAXINFO, lparam points to a MINMAXINFO that is ours to change
        // while the message is being handled.
        unsafe {
            let p = self.lparam as *mut MINMAXINFO;
            (*p).ptMinTrackSize = windows::Win32::Foundation::POINT { x: w, y: h };
        }
    }

    /// Whether a `WM_SETCURSOR` is about the client area (the frame's pointers are Windows').
    pub fn over_client(&self) -> bool {
        self.lparam & 0xFFFF == HTCLIENT
    }

    /// The files of a `WM_DROPFILES` ([`crate::Win::accept_files`]), which this ends.
    /// <https://learn.microsoft.com/en-us/windows/win32/shell/wm-dropfiles>
    pub fn dropped_files(&self) -> Vec<std::path::PathBuf> {
        use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
        if self.id != WM_DROPFILES || self.wparam == 0 {
            return Vec::new();
        }
        let drop = HDROP(self.wparam as *mut core::ffi::c_void);
        // SAFETY: for WM_DROPFILES wparam is a drop handle that is ours to read and, once,
        // to free; each buffer holds the length asked for plus the terminator.
        unsafe {
            let n = DragQueryFileW(drop, u32::MAX, None);
            let files = (0..n)
                .map(|i| {
                    let mut buf = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                    let got = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                    std::path::PathBuf::from(String::from_utf16_lossy(&buf[..got]))
                })
                .collect();
            DragFinish(drop);
            files
        }
    }

    /// Virtual-key code for keyboard messages.
    pub fn vkey(&self) -> u16 {
        self.wparam as u16
    }

    /// Suggested new window rectangle for `WM_DPICHANGED`, as (left, top, right, bottom).
    ///
    /// # Safety contract
    /// Only meaningful for `WM_DPICHANGED`, where Windows guarantees `lparam` points to a
    /// RECT valid for the duration of the message. Returns `None` for any other message.
    pub fn dpi_changed_rect(&self) -> Option<(i32, i32, i32, i32)> {
        if self.id != WM_DPICHANGED || self.lparam == 0 {
            return None;
        }
        // SAFETY: for WM_DPICHANGED, lparam is a pointer to a RECT owned by the system and
        // valid while the message is being handled; we copy it out immediately.
        let r = unsafe { *(self.lparam as *const windows::Win32::Foundation::RECT) };
        Some((r.left, r.top, r.right, r.bottom))
    }

    /// Where the user is dragging the window (or its edge) to, for `WM_MOVING` and
    /// `WM_SIZING`, whose `lparam` points to it as `WM_DPICHANGED`'s does.
    /// <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-moving>
    pub fn dragged_to(&self) -> Option<(i32, i32, i32, i32)> {
        if !matches!(self.id, WM_MOVING | WM_SIZING) || self.lparam == 0 {
            return None;
        }
        // SAFETY: for both messages, lparam is a pointer to a RECT owned by the system and
        // valid while the message is being handled; we copy it out immediately.
        let r = unsafe { *(self.lparam as *const windows::Win32::Foundation::RECT) };
        Some((r.left, r.top, r.right, r.bottom))
    }

    /// New DPI for `WM_DPICHANGED`.
    pub fn new_dpi(&self) -> u32 {
        (self.wparam & 0xFFFF) as u32
    }
}

/// A character outside the first plane (an emoji, some CJK) comes as two `WM_CHAR`s, a half
/// of it (a UTF-16 surrogate) each. They are put together here: a window keeps one of these
/// and lets every message through [`Halves::join`] first, so that `char::from_u32(wparam)`
/// gets the whole character.
/// <https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-char>
#[derive(Clone, Copy, Default, Debug)]
pub struct Halves(Option<u16>);

impl Halves {
    /// The character a `WM_CHAR` unit makes: `None` for a first half (it waits for the
    /// second) and for a second half without its first.
    pub fn unit(&mut self, unit: u16) -> Option<char> {
        match unit {
            0xD800..0xDC00 => {
                self.0 = Some(unit);
                None
            }
            0xDC00..0xE000 => char::decode_utf16([self.0.take()?, unit]).next()?.ok(),
            _ => {
                self.0 = None;
                char::from_u32(u32::from(unit))
            }
        }
    }

    /// The message as it is to be handled: a `WM_CHAR` of a half becomes one of the whole
    /// character once both came, and is `None` until then (it is to be eaten). Other
    /// messages are as they were.
    pub fn join(&mut self, m: Msg) -> Option<Msg> {
        if m.id != WM_CHAR {
            return Some(m);
        }
        match m.wparam {
            0xD800..0xE000 => {
                let c = self.unit(m.wparam as u16)?;
                Some(Msg {
                    wparam: c as usize,
                    ..m
                })
            }
            _ => {
                self.0 = None;
                Some(m)
            }
        }
    }
}

/// A message id shared between processes and windows by name (`RegisterWindowMessageW`).
pub fn register(name: &str) -> u32 {
    let w = crate::wide(name);
    // SAFETY: NUL-terminated name that outlives the call.
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(windows::core::PCWSTR(
            w.as_ptr(),
        ))
    }
}

/// When, and what is to be done then.
type Quiet = (Instant, fn());

thread_local! {
    static QUIET: Cell<Option<Quiet>> = const { Cell::new(None) };
}

/// Has this thread's message loop call `f` in `ms` milliseconds, once, unless it is asked
/// again before: for tidying up after something that happens often, when it has stopped.
pub fn when_quiet(ms: u32, f: fn()) {
    QUIET.set(Some((Instant::now() + Duration::from_millis(ms.into()), f)));
}

/// It is done already.
pub fn not_when_quiet() {
    QUIET.set(None);
}

/// Waits for a message as long as [`when_quiet`] says; whether it is time.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-msgwaitformultipleobjectsex>
fn wait_for_quiet(at: Instant) -> bool {
    let left = at.saturating_duration_since(Instant::now());
    // Up to the next whole millisecond, or it would be asked again for the rest of it.
    let ms = left.as_micros().div_ceil(1000) as u32;
    // SAFETY: no handles; messages that were there before count, too.
    ms == 0
        || unsafe { MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }
            == WAIT_TIMEOUT
}

/// Runs the thread's message loop until `WM_QUIT`. The thread sleeps in `GetMessageW` while
/// there is nothing to do: no polling, no timers unless a window asks for one.
pub fn run_message_loop() -> i32 {
    let mut msg = MSG::default();
    loop {
        if let Some((at, f)) = QUIET.get() {
            if wait_for_quiet(at) {
                QUIET.set(None);
                f();
            }
            // Not GetMessageW: what woke it may be no message for it to get.
            // SAFETY: as in `handle_waiting`.
            unsafe {
                if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return msg.wParam.0 as i32;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            continue;
        }
        // SAFETY: `msg` outlives the call. GetMessageW returns -1 on error, 0 on WM_QUIT.
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
        if r == 0 {
            return msg.wParam.0 as i32;
        }
        if r == -1 {
            return -1;
        }
        // SAFETY: `msg` was filled by GetMessageW. TranslateMessage's BOOL only reports
        // whether a character message was generated.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Handles the messages that wait now, for what draws all the time (a screen saver) and has
/// its own loop. `Some` when the loop is to end, with the exit code.
pub fn handle_waiting() -> Option<i32> {
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` outlives the calls and was filled when it is dispatched.
        unsafe {
            if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                return None;
            }
            if msg.message == WM_QUIT {
                return Some(msg.wParam.0 as i32);
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Waits up to `most` for what other threads send to this one's windows (`SendMessage`), and
/// answers what was sent meanwhile; what was posted, and input, stay in the queue. For a
/// window's thread that waits on a worker which waits on it in turn: a preview handler's
/// window lies in ours, and asks it something when it goes. (A handler that is busy hands
/// such messages to `DefWindowProcW`.)
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-msgwaitformultipleobjectsex>
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-peekmessagew>
pub fn answer_sent(most: Duration) {
    let ms = u32::try_from(most.as_millis()).unwrap_or(u32::MAX - 1);
    let mut msg = MSG::default();
    // SAFETY: no handles; `msg` outlives the call, which only answers sent messages and
    // removes nothing from the queue.
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(None, ms, QS_SENDMESSAGE, MWMO_NONE);
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
    }
}

/// Waits until there is a message to handle.
pub fn wait() {
    // SAFETY: no arguments.
    let _ = unsafe { WaitMessage() };
}

/// Ends the current thread's message loop.
pub fn post_quit(code: i32) {
    // SAFETY: no pointers; affects only the calling thread's queue.
    unsafe { PostQuitMessage(code) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse(x: i16, y: i16) -> Msg {
        let lparam = ((y as u16 as isize) << 16) | (x as u16 as isize);
        Msg {
            id: WM_MOUSEMOVE,
            wparam: 0,
            lparam,
        }
    }

    #[test]
    fn point_decodes_signed_coordinates() {
        // Negative coordinates occur on monitors left of or above the primary one.
        assert_eq!(mouse(10, 20).point(), (10, 20));
        assert_eq!(mouse(-5, -1).point(), (-5, -1));
        assert_eq!(
            mouse(i16::MIN, i16::MAX).point(),
            (i16::MIN as i32, i16::MAX as i32)
        );
    }

    #[test]
    fn wheel_delta_is_signed() {
        let up = Msg {
            id: WM_MOUSEWHEEL,
            wparam: (120usize) << 16,
            lparam: 0,
        };
        let down = Msg {
            id: WM_MOUSEWHEEL,
            wparam: ((-240i16 as u16) as usize) << 16,
            lparam: 0,
        };
        assert_eq!(up.wheel_delta(), 120);
        assert_eq!(down.wheel_delta(), -240);
    }

    #[test]
    fn dpi_changed_rect_ignores_other_messages() {
        let m = Msg {
            id: WM_SIZE,
            wparam: 0,
            lparam: 1234,
        };
        assert_eq!(m.dpi_changed_rect(), None);
    }

    /// What a window handles of the `WM_CHAR`s Windows sends for a text.
    fn typed(halves: &mut Halves, units: impl IntoIterator<Item = u16>) -> String {
        let mut out = String::new();
        for u in units {
            let m = Msg {
                id: WM_CHAR,
                wparam: usize::from(u),
                lparam: 1,
            };
            if let Some(m) = halves.join(m) {
                out.extend(char::from_u32(m.wparam as u32));
            }
        }
        out
    }

    #[test]
    fn halves_of_a_character_are_joined() {
        let mut h = Halves::default();
        for text in ["😀", "a😀b", "𝄞 日本 𠀋", "👍🏽", "\u{10FFFF}", "e\u{301}"] {
            assert_eq!(typed(&mut h, text.encode_utf16()), text);
        }
        // A half without its other one is no character.
        assert_eq!(typed(&mut h, [0xDE00, 0x61]), "a");
        assert_eq!(typed(&mut h, [0xD83D, 0x61, 0xDE00, 0x62]), "ab");
        assert_eq!(typed(&mut h, [0xD83D, 0xD83D, 0xDE00]), "😀");
        // Other messages go through, and do not part the halves.
        let mut h = Halves::default();
        let size = Msg {
            id: WM_SIZE,
            wparam: 0xD83D,
            lparam: 7,
        };
        assert_eq!(typed(&mut h, [0xD83D]), "");
        assert_eq!(
            h.join(size).map(|m| (m.wparam, m.lparam)),
            Some((0xD83D, 7))
        );
        assert_eq!(typed(&mut h, [0xDE00]), "😀");
        // One unit at a time, as the helper gives it.
        assert_eq!(h.unit(0xD83D), None);
        assert_eq!(h.unit(0xDE00), Some('😀'));
        assert_eq!(h.unit(u16::from(b'x')), Some('x'));
        assert_eq!(h.unit(0xDE00), None);
    }
}
