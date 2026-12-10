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
    handles().into_iter().filter_map(rects).collect()
}

fn handles() -> Vec<HMONITOR> {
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
    handles
}

/// Every display with its device's name (`\\.\DISPLAY1`).
pub(crate) fn by_device() -> Vec<(HMONITOR, String)> {
    let all = handles().into_iter();
    all.filter_map(|h| Some((h, names(h)?.1))).collect()
}

/// The main display's device.
pub(crate) fn primary_device() -> Option<String> {
    // SAFETY: plain value arguments; DEFAULTTOPRIMARY always returns a monitor.
    let h = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    Some(names(h)?.1)
}

/// A display, with a name that stays the same when displays come and go.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Named {
    pub name: String,
    pub rects: MonitorRects,
    pub primary: bool,
}

/// The dots per inch of the display at a point, or nearest to it.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellscalingapi/nf-shellscalingapi-getdpiformonitor>
pub fn dpi_at(x: i32, y: i32) -> u32 {
    use windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let (mut dx, mut dy) = (0, 0);
    // SAFETY: plain values and out-pointers that outlive the call.
    let ok = unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok()
    };
    if ok && dx > 0 { dx } else { 96 }
}

/// Every display with its name, the primary one first.
pub fn named() -> Vec<Named> {
    let mut v: Vec<Named> = handles()
        .into_iter()
        .filter_map(|h| {
            let (rects, primary) = rects(h)?;
            let (name, _) = names(h)?;
            Some(Named {
                name,
                rects,
                primary,
            })
        })
        .collect();
    v.sort_by_key(|m| (!m.primary, m.rects.monitor.left, m.rects.monitor.top));
    v
}

/// Every display's name that stays the same, and its device's ("DISPLAY1", with Windows'
/// prefix).
pub fn devices() -> Vec<(String, String)> {
    handles().into_iter().filter_map(names).collect()
}

/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumdisplaydevicesw>
/// (with `EDD_GET_DEVICE_INTERFACE_NAME` the monitor's `DeviceID` is its device interface
/// name: "DISPLAY", model, port and a GUID, between number signs)
fn names(h: HMONITOR) -> Option<(String, String)> {
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW, MONITORINFOEXW};
    use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;
    use windows::core::PCWSTR;
    let text = |b: &[u16]| {
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf16_lossy(&b[..n])
    };
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut dd = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // SAFETY: both structures have their size set and outlive the calls; a
    // MONITORINFOEXW starts with the MONITORINFO the first one takes.
    let found = unsafe {
        GetMonitorInfoW(h, (&mut mi as *mut MONITORINFOEXW).cast()).as_bool()
            && EnumDisplayDevicesW(
                PCWSTR(mi.szDevice.as_ptr()),
                0,
                &mut dd,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
            .as_bool()
    };
    let id = text(&dd.DeviceID);
    let part: Vec<&str> = id.split('#').collect();
    let name = match part[..] {
        [_, model, port, _] if found => format!("{model}#{port}"),
        _ => text(&mi.szDevice),
    };
    Some((name, text(&mi.szDevice)))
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

/// Moves the mouse pointer.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setcursorpos>
pub fn set_cursor(x: i32, y: i32) {
    // SAFETY: plain values.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursorPos(x, y) };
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
/// count (also where nothing takes room from it: no taskbar without Explorer); Windows' shell
/// surfaces and this process's windows are not apps.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowrect>
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-monitorfromwindow>
pub fn fullscreen_monitor(h: crate::Hwnd) -> Option<MonitorRects> {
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
    let m = covered_by(h)?;
    let only_maximized = m.work == m.monitor && h.is_maximized() && h.has_caption();
    (!only_maximized).then_some(m)
}

/// The monitor window `h` covers completely, whatever window it is.
pub(crate) fn covered_by(h: crate::Hwnd) -> Option<MonitorRects> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
    let w = h.rect()?;
    // SAFETY: a plain query; DEFAULTTONULL returns null off-screen.
    let hmon = unsafe { MonitorFromWindow(h.raw(), MONITOR_DEFAULTTONULL) };
    if hmon.is_invalid() {
        return None;
    }
    let (m, _) = rects(hmon)?;
    (w.left <= m.monitor.left
        && w.top <= m.monitor.top
        && w.right >= m.monitor.right
        && w.bottom >= m.monitor.bottom)
        .then_some(m)
}

/// How often the main display shows a new frame each second.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumdisplaysettingsw>
pub fn refresh_rate() -> u32 {
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut dm = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: no name is the main display; `dm` says its size and outlives the call.
    let ok = unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool();
    match dm.dmDisplayFrequency {
        hz if ok && hz > 1 => hz,
        _ => 60, // the driver's own
    }
}
