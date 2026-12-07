//! The desktop wallpaper of a monitor, through `IDesktopWallpaper` (Microsoft Learn:
//! "IDesktopWallpaper interface"). Needs a COM apartment on the thread.

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DWPOS_SPAN, DWPOS_STRETCH, DWPOS_TILE, DesktopWallpaper,
    IDesktopWallpaper,
};
use windows::core::{PCWSTR, PWSTR};

use crate::PxRect;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fit {
    Center,
    Tile,
    Stretch,
    Fit,
    Fill,
    Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wallpaper {
    /// Image file, or `None` for a solid color background.
    pub path: Option<String>,
    pub fit: Fit,
    /// Background color (r, g, b), shown around a fitted or centered image.
    pub background: (u8, u8, u8),
}

/// Takes ownership of a COM-allocated string.
fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: `p` is a NUL-terminated string allocated by the callee with CoTaskMemAlloc; it is
    // read once and freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

/// The wallpaper shown on the monitor whose rectangle is `monitor`.
pub fn for_monitor(monitor: PxRect) -> crate::Result<Wallpaper> {
    // SAFETY: COM must be initialized on this thread (documented); every interface is released
    // on drop and every returned string is freed by `take`.
    unsafe {
        let dw: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        let mut path = String::new();
        for i in 0..dw.GetMonitorDevicePathCount()? {
            let id = take(dw.GetMonitorDevicePathAt(i)?);
            let wid = crate::wide(&id);
            if dw
                .GetMonitorRECT(PCWSTR(wid.as_ptr()))
                .is_ok_and(|r| PxRect::from(r) == monitor)
            {
                path = take(dw.GetWallpaper(PCWSTR(wid.as_ptr()))?);
                break;
            }
        }
        let fit = match dw.GetPosition()? {
            DWPOS_CENTER => Fit::Center,
            DWPOS_TILE => Fit::Tile,
            DWPOS_STRETCH => Fit::Stretch,
            DWPOS_FIT => Fit::Fit,
            DWPOS_SPAN => Fit::Span,
            DWPOS_FILL => Fit::Fill,
            _ => Fit::Fill,
        };
        let c = dw.GetBackgroundColor()?.0; // 0x00BBGGRR
        Ok(Wallpaper {
            path: (!path.is_empty()).then_some(path),
            fit,
            background: (c as u8, (c >> 8) as u8, (c >> 16) as u8),
        })
    }
}

/// Shows `path` on every monitor (`IDesktopWallpaper::SetWallpaper` with no monitor id).
pub fn set_all(path: &str) -> crate::Result<()> {
    let w = crate::wide(path);
    // SAFETY: COM is initialized on this thread; a null monitor id means all monitors.
    unsafe {
        let dw: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        dw.SetWallpaper(PCWSTR::null(), PCWSTR(w.as_ptr()))
    }
}
