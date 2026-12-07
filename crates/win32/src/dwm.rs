//! Documented DWM window attributes only (review C6). `SetWindowCompositionAttribute` and
//! other undocumented composition calls are prohibited outside a disabled-by-default
//! feature flag.

use core::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_MAINWINDOW, DWMSBT_NONE,
    DWMSBT_TRANSIENTWINDOW, DWMWA_CLOAKED, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::core::BOOL;

use crate::Hwnd;

/// System backdrop material (Windows 11 22H2 and later).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backdrop {
    /// Opaque. Use on battery, in fullscreen gaming, over remote desktop (spec §3).
    None,
    /// Mica: wallpaper-tinted, for long-lived main windows.
    Mica,
    /// Acrylic: blurred, for transient and floating surfaces such as the dock and menus.
    Acrylic,
}

fn set_attr<T>(
    hwnd: HWND,
    attr: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE,
    value: &T,
) -> crate::Result<()> {
    // SAFETY: `value` is a valid, initialized `T` that outlives the call, and the size passed
    // is exactly `size_of::<T>()`. Callers pass the type DWM documents for `attr`.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attr,
            value as *const T as *const c_void,
            size_of::<T>() as u32,
        )
    }
}

/// Applies the backdrop. The client area must be drawn with transparent pixels where the
/// material should show, which is why the frame is extended into the whole client area.
/// `Backdrop::None` also restores the normal frame, so DWM stops spending GPU time on it.
pub fn set_backdrop(win: Hwnd, backdrop: Backdrop) -> crate::Result<()> {
    let hwnd = win.raw();
    let (kind, margin): (DWM_SYSTEMBACKDROP_TYPE, i32) = match backdrop {
        Backdrop::None => (DWMSBT_NONE, 0),
        Backdrop::Mica => (DWMSBT_MAINWINDOW, -1),
        Backdrop::Acrylic => (DWMSBT_TRANSIENTWINDOW, -1),
    };
    let margins = MARGINS {
        cxLeftWidth: margin,
        cxRightWidth: margin,
        cyTopHeight: margin,
        cyBottomHeight: margin,
    };
    // SAFETY: `margins` is a valid MARGINS that outlives the call.
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins)? };
    set_attr(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind)
}

pub fn set_dark_mode(win: Hwnd, dark: bool) -> crate::Result<()> {
    set_attr(win.raw(), DWMWA_USE_IMMERSIVE_DARK_MODE, &BOOL::from(dark))
}

pub fn set_round_corners(win: Hwnd) -> crate::Result<()> {
    let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
    set_attr(win.raw(), DWMWA_WINDOW_CORNER_PREFERENCE, &pref)
}

/// Whether DWM is hiding the window (suspended UWP apps, windows on other virtual desktops).
/// Cloaked windows are visible to `IsWindowVisible` but not on screen.
pub fn is_cloaked(win: Hwnd) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is a u32 as documented for DWMWA_CLOAKED and outlives the call.
    let r = unsafe {
        DwmGetWindowAttribute(
            win.raw(),
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            4,
        )
    };
    r.is_ok() && cloaked != 0
}

/// A window's visible bounds (without the invisible resize borders `GetWindowRect`
/// includes), physical pixels.
/// <https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute>
pub fn frame_bounds(win: Hwnd) -> Option<crate::PxRect> {
    let mut r = windows::Win32::Foundation::RECT::default();
    // SAFETY: `r` is a RECT as documented for DWMWA_EXTENDED_FRAME_BOUNDS and outlives the call.
    unsafe {
        DwmGetWindowAttribute(
            win.raw(),
            windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut c_void,
            size_of::<windows::Win32::Foundation::RECT>() as u32,
        )
    }
    .ok()
    .map(|()| crate::PxRect::from(r))
}

/// A live DWM thumbnail of another window, drawn by the compositor into one of our windows.
/// Unregistered on drop (Microsoft Learn: "DWM Thumbnail Overview", `DwmRegisterThumbnail`).
pub struct Thumbnail(isize);

impl Thumbnail {
    /// Registers a thumbnail of `source` drawn into `destination` (one of our top-level
    /// windows). It stays invisible until [`Thumbnail::place`].
    pub fn register(destination: Hwnd, source: Hwnd) -> crate::Result<Self> {
        // SAFETY: both handles are validated by DWM; the returned id is ours to unregister.
        let id = unsafe {
            windows::Win32::Graphics::Dwm::DwmRegisterThumbnail(destination.raw(), source.raw())?
        };
        Ok(Self(id))
    }

    /// The source window's size in pixels.
    pub fn source_size(&self) -> Option<(i32, i32)> {
        // SAFETY: live thumbnail id.
        let s =
            unsafe { windows::Win32::Graphics::Dwm::DwmQueryThumbnailSourceSize(self.0) }.ok()?;
        Some((s.cx, s.cy))
    }

    /// Shows the thumbnail in `rect` (client pixels of the destination window).
    pub fn place(&self, rect: crate::PxRect) -> crate::Result<()> {
        use windows::Win32::Graphics::Dwm::{
            DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
            DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmUpdateThumbnailProperties,
        };
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: windows::Win32::Foundation::RECT {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            },
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
            ..Default::default()
        };
        // SAFETY: live thumbnail id; `props` outlives the call.
        unsafe { DwmUpdateThumbnailProperties(self.0, &props) }
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        // SAFETY: unregisters the id returned by `register`, once.
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail(self.0) };
    }
}
