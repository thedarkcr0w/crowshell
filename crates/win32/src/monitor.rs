//! Monitor geometry.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};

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
