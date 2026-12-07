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

/// The first display that is not the primary one.
pub fn secondary() -> Option<MonitorRects> {
    all()
        .into_iter()
        .find(|(_, primary)| !primary)
        .map(|(m, _)| m)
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
