//! The stock Windows taskbar, for running the dock in its place while Explorer runs
//! (compatibility mode, spec §4; not the strict takeover, which has no Explorer at all).
//!
//! Hiding uses documented calls only: `SHAppBarMessage(ABM_SETSTATE, ABS_AUTOHIDE)` releases the
//! taskbar's reserved screen space, and `ShowWindowAsync(SW_HIDE)` hides its window. Explorer
//! shows the window again in some situations (and on restart), so callers re-hide it on
//! `EVENT_OBJECT_SHOW` and on the `TaskbarCreated` broadcast. `ABM_SETSTATE` changes a stored
//! user setting: callers must save the original state and restore it.
//!
//! Microsoft Learn: `SHAppBarMessage` (`ABM_GETSTATE`, `ABM_SETSTATE`), `FindWindowExW`,
//! `RegisterWindowMessageW` ("TaskbarCreated" is documented under `Shell_NotifyIcon`).

use windows::Win32::Foundation::LPARAM;
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, RegisterWindowMessageW, SW_HIDE, SW_SHOWNA, ShowWindowAsync,
};
use windows::core::{PCWSTR, w};

pub use windows::Win32::UI::Shell::{ABS_ALWAYSONTOP, ABS_AUTOHIDE};

use crate::Hwnd;

/// The primary taskbar window (`Shell_TrayWnd`), if Explorer's taskbar exists. Windows of this
/// process and of others than Explorer are skipped: the dock's tray host (`trayhost`,
/// ADR-0004) registers the same class.
pub fn primary() -> Option<Hwnd> {
    let me = std::process::id();
    all_of_class(w!("Shell_TrayWnd")).into_iter().find(|h| {
        h.process_id().filter(|p| *p != me).is_some_and(|p| {
            crate::process::image_path(p)
                .is_ok_and(|exe| exe.to_lowercase().ends_with(r"\explorer.exe"))
        })
    })
}

/// Ends the Explorer that is the shell (the owner of the taskbar). With the exit code 1
/// Windows takes it as meant and does not start it again.
pub fn close_explorer() -> crate::Result<()> {
    let pid = primary()
        .and_then(Hwnd::process_id)
        .ok_or_else(crate::Error::empty)?;
    crate::procs::terminate(pid)
}

/// Explorer's taskbar button thumbnail popup. It can be left on screen when the taskbar is
/// hidden while the popup is open.
pub const THUMBNAIL_CLASS: &str = "TaskListThumbnailWnd";

/// Taskbars of the other monitors (`Shell_SecondaryTrayWnd`).
pub fn secondaries() -> Vec<Hwnd> {
    all_of_class(w!("Shell_SecondaryTrayWnd"))
}

/// Hides any taskbar thumbnail popups that are showing.
pub fn hide_thumbnails() {
    for h in all_of_class(w!("TaskListThumbnailWnd")) {
        if h.is_visible() {
            set_visible(h, false);
        }
    }
}

fn all_of_class(class: PCWSTR) -> Vec<Hwnd> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        // SAFETY: `class` is a static NUL-terminated literal; `after` is a previously returned
        // top-level window or None.
        let next = unsafe { FindWindowExW(None, after, class, PCWSTR::null()) };
        match next {
            Ok(h) if !h.is_invalid() => {
                out.push(Hwnd::from_raw(h));
                after = Some(h);
            }
            _ => break,
        }
        if out.len() > 16 {
            break; // defensive bound
        }
    }
    out
}

fn data() -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: primary().map(|h| h.raw()).unwrap_or_default(),
        ..Default::default()
    }
}

/// The taskbar's `ABS_AUTOHIDE` / `ABS_ALWAYSONTOP` state bits.
pub fn state() -> u32 {
    let mut d = data();
    // SAFETY: `d` is initialized and outlives the call.
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) as u32 & (ABS_AUTOHIDE | ABS_ALWAYSONTOP) }
}

/// Sets the taskbar's state bits (a stored user setting).
pub fn set_state(bits: u32) {
    let mut d = data();
    d.lParam = LPARAM((bits & (ABS_AUTOHIDE | ABS_ALWAYSONTOP)) as isize);
    // SAFETY: as above.
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
}

/// Hides or shows a taskbar window without waiting for Explorer.
pub fn set_visible(h: Hwnd, visible: bool) {
    let cmd = if visible { SW_SHOWNA } else { SW_HIDE };
    // SAFETY: Explorer's window, validated by the system; the call only posts the request.
    let _ = unsafe { ShowWindowAsync(h.raw(), cmd) };
}

/// The message Explorer broadcasts to top-level windows when its taskbar is (re)created.
pub fn taskbar_created_message() -> u32 {
    // SAFETY: static NUL-terminated literal.
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// Moves minimized windows off the screen. Windows does it where there is a taskbar
/// (Explorer's); without one it leaves a title bar of each in a corner of the screen, even
/// when asked not to ([`hide_minimized_windows`]).
pub fn park_minimized_windows() {
    use windows::Win32::UI::WindowsAndMessaging::{
        SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };
    /// Where Windows puts them.
    const AWAY: i32 = -32000;
    for h in crate::toplevel::enumerate() {
        if h.is_visible() && h.is_minimized() && h.rect().is_some_and(|r| r.left > AWAY + 2000) {
            // SAFETY: position only, without activation and without waiting for the window's
            // thread; a window that is gone is an error that does not matter. Where it comes
            // back to is kept elsewhere (its normal position).
            let _ = unsafe {
                SetWindowPos(
                    h.raw(),
                    None,
                    AWAY,
                    AWAY,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                )
            };
        }
    }
}

/// Makes minimized windows disappear instead of shrinking to little title bars on the desktop,
/// as a shell does (Explorer does it itself). For this session only.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-minimizedmetrics>
pub fn hide_minimized_windows() -> crate::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{
        ARW_HIDE, MINIMIZEDMETRICS, MINIMIZEDMETRICS_ARRANGE, SPI_GETMINIMIZEDMETRICS,
        SPI_SETMINIMIZEDMETRICS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut m = MINIMIZEDMETRICS {
        cbSize: size_of::<MINIMIZEDMETRICS>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure has its size set, as documented, and outlives both calls.
    unsafe {
        SystemParametersInfoW(
            SPI_GETMINIMIZEDMETRICS,
            m.cbSize,
            Some((&mut m as *mut MINIMIZEDMETRICS).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
        m.iArrange = MINIMIZEDMETRICS_ARRANGE(m.iArrange.0 | ARW_HIDE);
        crate::sysparam::set(
            SPI_SETMINIMIZEDMETRICS,
            m.cbSize,
            Some((&mut m as *mut MINIMIZEDMETRICS).cast()),
        )
    }
}
