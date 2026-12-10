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
    /// Nothing: what is behind shows through (Aero-glass, clear).
    Clear,
    /// What is behind, blurred (Aero-glass, blurry). Uses the undocumented
    /// `SetWindowCompositionAttribute`, which is why Aero-glass is off until asked for.
    Blur,
}

/// Sets DWM's "blur behind", which on Windows 11 only means that transparent pixels of the
/// whole window, frame included, show what is behind it.
/// <https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmenableblurbehindwindow>
fn set_see_through(hwnd: HWND, on: bool) -> crate::Result<()> {
    use windows::Win32::Graphics::Dwm::{
        DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND, DwmEnableBlurBehindWindow,
    };
    use windows::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject};
    // SAFETY: an empty region of ours, deleted after the call that copies it.
    unsafe {
        let region = CreateRectRgn(0, 0, -1, -1);
        let bb = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
            fEnable: on.into(),
            hRgnBlur: region,
            fTransitionOnMaximized: false.into(),
        };
        let r = DwmEnableBlurBehindWindow(hwnd, &bb);
        let _ = DeleteObject(region.into());
        r
    }
}

/// Turns the accent blur of a window on or off. False when this Windows has no such thing.
fn set_accent_blur(hwnd: HWND, on: bool) -> bool {
    #[repr(C)]
    struct Policy {
        state: i32,
        flags: u32,
        color: u32,
        animation: i32,
    }
    #[repr(C)]
    struct Data {
        attribute: i32,
        data: *mut c_void,
        size: usize,
    }
    type Set = unsafe extern "system" fn(HWND, *mut Data) -> BOOL;
    const WCA_ACCENT_POLICY: i32 = 19;
    const ACCENT_ENABLE_BLURBEHIND: i32 = 3;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    // SAFETY: user32 is always loaded; the function, when there is one, has this signature
    // (unchanged since Windows 10); both structs outlive the call.
    unsafe {
        let Some(f) = GetModuleHandleW(windows::core::w!("user32.dll"))
            .ok()
            .and_then(|m| GetProcAddress(m, windows::core::s!("SetWindowCompositionAttribute")))
        else {
            return false;
        };
        let set = core::mem::transmute::<unsafe extern "system" fn() -> isize, Set>(f);
        let mut policy = Policy {
            state: if on { ACCENT_ENABLE_BLURBEHIND } else { 0 },
            flags: 0,
            color: 0,
            animation: 0,
        };
        let mut data = Data {
            attribute: WCA_ACCENT_POLICY,
            data: &mut policy as *mut Policy as *mut c_void,
            size: size_of::<Policy>(),
        };
        set(hwnd, &mut data).as_bool()
    }
}

thread_local! {
    /// The windows Aero-glass changed, to be put back.
    static GLASSY: core::cell::RefCell<Vec<(isize, Backdrop)>> =
        const { core::cell::RefCell::new(Vec::new()) };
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
    let key = hwnd.0 as isize;
    let glassy = matches!(backdrop, Backdrop::Clear | Backdrop::Blur);
    let before = GLASSY.with(|g| {
        let mut g = g.borrow_mut();
        let at = g.iter().position(|(h, _)| *h == key);
        let before = at.map(|i| g.swap_remove(i).1);
        if glassy {
            g.push((key, backdrop));
        }
        before
    });
    if before == Some(Backdrop::Blur) && backdrop != Backdrop::Blur {
        set_accent_blur(hwnd, false);
    }
    if before.is_some() && !glassy {
        let _ = set_see_through(hwnd, false);
    }
    let (kind, margin): (DWM_SYSTEMBACKDROP_TYPE, i32) = match backdrop {
        Backdrop::None => (DWMSBT_NONE, 0),
        Backdrop::Mica => (DWMSBT_MAINWINDOW, -1),
        Backdrop::Acrylic => (DWMSBT_TRANSIENTWINDOW, -1),
        Backdrop::Clear | Backdrop::Blur => (DWMSBT_NONE, -1),
    };
    let margins = MARGINS {
        cxLeftWidth: margin,
        cxRightWidth: margin,
        cyTopHeight: margin,
        cyBottomHeight: margin,
    };
    // SAFETY: `margins` is a valid MARGINS that outlives the call.
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins)? };
    set_attr(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind)?;
    if glassy {
        set_see_through(hwnd, true)?;
    }
    if backdrop == Backdrop::Blur && !set_accent_blur(hwnd, true) {
        return Err(crate::Error::from_thread());
    }
    Ok(())
}

pub fn set_dark_mode(win: Hwnd, dark: bool) -> crate::Result<()> {
    set_attr(win.raw(), DWMWA_USE_IMMERSIVE_DARK_MODE, &BOOL::from(dark))
}

pub fn set_round_corners(win: Hwnd) -> crate::Result<()> {
    let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
    set_attr(win.raw(), DWMWA_WINDOW_CORNER_PREFERENCE, &pref)
}

/// Keeps a window of ours off the screen although it is shown, so that it can be painted
/// before it is seen.
/// <https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute>
/// (`DWMWA_CLOAK`)
pub fn cloak(win: Hwnd, on: bool) -> crate::Result<()> {
    use windows::Win32::Graphics::Dwm::DWMWA_CLOAK;
    set_attr(win.raw(), DWMWA_CLOAK, &BOOL::from(on))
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
        self.place_faded(rect, 255)
    }

    /// [`Thumbnail::place`], see-through: an opacity of 0 is nothing, 255 all of it.
    pub fn place_faded(&self, rect: crate::PxRect, opacity: u8) -> crate::Result<()> {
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
            opacity,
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
