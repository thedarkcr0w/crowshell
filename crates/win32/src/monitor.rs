//! Monitor geometry.

use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint,
};
use windows::core::BOOL;

use crate::PxRect;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MonitorRects {
    /// The whole monitor, in virtual-screen physical pixels.
    pub monitor: PxRect,
    /// The monitor minus reserved bands (taskbar, appbars).
    pub work: PxRect,
}

/// The primary monitor (the one containing the virtual-screen origin).
pub fn primary() -> Option<MonitorRects> {
    // SAFETY: plain value arguments; DEFAULTTOPRIMARY never returns null on a running session.
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `mi` has cbSize set and outlives the call.
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }
    Some(MonitorRects {
        monitor: PxRect::from(mi.rcMonitor),
        work: PxRect::from(mi.rcWork),
    })
}

fn rects(hmon: HMONITOR) -> Option<(MonitorRects, bool)> {
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `mi` has cbSize set and outlives the call.
    if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return None;
    }
    const MONITORINFOF_PRIMARY: u32 = 1;
    Some((
        MonitorRects {
            monitor: PxRect::from(mi.rcMonitor),
            work: PxRect::from(mi.rcWork),
        },
        mi.dwFlags & MONITORINFOF_PRIMARY != 0,
    ))
}

/// Every display, with whether it is the primary one.
pub fn all() -> Vec<(MonitorRects, bool)> {
    unsafe extern "system" fn push(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `&mut Vec` passed below, valid for the whole enumeration.
        let v = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        v.push(h);
        BOOL::from(true)
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only uses `data` as the vector above, which outlives the call.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(push),
            LPARAM(&mut handles as *mut Vec<HMONITOR> as isize),
        )
    };
    handles.into_iter().filter_map(rects).collect()
}

/// The display a window is on (or nearest to).
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-monitorfromwindow>
pub fn of_window(h: crate::Hwnd) -> Option<MonitorRects> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    // SAFETY: a plain query; DEFAULTTONEAREST always returns a monitor for a live window.
    let hmon = unsafe { MonitorFromWindow(h.raw(), MONITOR_DEFAULTTONEAREST) };
    if hmon.is_invalid() {
        return None;
    }
    rects(hmon).map(|(m, _)| m)
}

/// The first display that is not the primary one.
pub fn secondary() -> Option<MonitorRects> {
    all()
        .into_iter()
        .find(|(_, primary)| !primary)
        .map(|(m, _)| m)
}

/// Where an app window goes for an automated check. With `CROWSHELL_TEST_MONITOR=secondary`
/// it is the work area of a non-primary display (`Ok(Some(area))`: show it there without
/// activation); with no such display it is `Err`, and the app must not open at all, since
/// falling back to the main display is exactly what the check must avoid. With
/// `CROWSHELL_TEST_MONITOR=hidden` it is an empty area: the window is made but not shown at
/// all (a posted `WM_PAINT` still draws it), for measuring without one. `Ok(None)` when
/// the variable is not set: open normally.
pub fn test_area() -> Result<Option<PxRect>, &'static str> {
    match std::env::var("CROWSHELL_TEST_MONITOR").as_deref() {
        Ok("hidden") => Ok(Some(PxRect::default())),
        Ok("secondary") => secondary()
            .map(|m| Some(m.work))
            .ok_or("CROWSHELL_TEST_MONITOR=secondary: no second display, not opening"),
        _ => Ok(None),
    }
}

/// The display containing (or nearest to) a point in virtual-screen pixels.
pub fn containing(x: i32, y: i32) -> Option<MonitorRects> {
    use windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST;
    // SAFETY: plain value arguments; DEFAULTTONEAREST always returns a monitor.
    let h = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    rects(h).map(|(m, _)| m)
}

/// The cursor's position on the virtual screen, physical pixels.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getcursorpos>
pub fn cursor() -> Option<(i32, i32)> {
    let mut p = windows::Win32::Foundation::POINT::default();
    // SAFETY: `p` outlives the call.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) }
        .ok()
        .map(|()| (p.x, p.y))
}

/// Windows' own shell surfaces: the desktop, the stock taskbar, and the Start menu, search,
/// Win+X menu, task view, notification center and input switcher. Several of them are windows
/// as large as the monitor, so they would pass for a fullscreen app.
fn is_shell_surface(h: crate::Hwnd) -> bool {
    const CLASSES: [&str; 12] = [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "Windows.UI.Core.CoreWindow",
        "XamlExplorerHostIslandWindow",
        "ForegroundStaging",
        "MultitaskingViewFrame",
        "TaskSwitcherWnd",
        "Shell_InputSwitchTopLevelWindow",
        "LauncherTipWnd",
        "TopLevelWindowForOverflowXamlIsland",
    ];
    const PROCESSES: [&str; 7] = [
        "startmenuexperiencehost.exe",
        "searchhost.exe",
        "searchapp.exe",
        "shellexperiencehost.exe",
        "shellhost.exe",
        "textinputhost.exe",
        "lockapp.exe",
    ];
    if CLASSES.contains(&h.class_name().as_str()) {
        return true;
    }
    let exe = h
        .process_id()
        .and_then(|p| crate::process::image_path(p).ok())
        .unwrap_or_default()
        .to_lowercase();
    let name = exe.rsplit(['\\', '/']).next().unwrap_or("");
    PROCESSES.contains(&name)
}

/// The monitor a fullscreen window covers, when `h` is one: its window rectangle covers the
/// whole monitor (games, videos, F11). Maximized windows stop at the work area, so they do not
/// count; Windows' shell surfaces and this process's windows are not apps.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowrect>
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-monitorfromwindow>
pub fn fullscreen_monitor(h: crate::Hwnd) -> Option<MonitorRects> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    if h.process_id() == Some(std::process::id()) {
        return None;
    }
    if is_shell_surface(h) {
        return None;
    }
    // Only windows that would get a taskbar button (games, players, browsers): popups,
    // menus and shell surfaces never count, whatever their size.
    if crate::toplevel::eligibility(h) != crate::toplevel::Eligibility::Listed {
        return None;
    }
    if !h.is_visible() || h.is_minimized() {
        return None;
    }
    let mut r = RECT::default();
    // SAFETY: `r` outlives the call; a stale handle fails.
    unsafe { GetWindowRect(h.raw(), &mut r) }.ok()?;
    // SAFETY: a plain query; DEFAULTTONULL returns null off-screen.
    let hmon = unsafe { MonitorFromWindow(h.raw(), MONITOR_DEFAULTTONULL) };
    if hmon.is_invalid() {
        return None;
    }
    let (m, _) = rects(hmon)?;
    let w = PxRect::from(r);
    (w.left <= m.monitor.left
        && w.top <= m.monitor.top
        && w.right >= m.monitor.right
        && w.bottom >= m.monitor.bottom)
        .then_some(m)
}
