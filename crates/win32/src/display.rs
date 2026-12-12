//! Display modes: what each attached display runs at and what it can run at, and changing the
//! resolution, refresh rate, orientation, main display and HDR.
//!
//! Modes come from `EnumDisplaySettingsExW` and are changed with `ChangeDisplaySettingsExW`
//! (always tested with `CDS_TEST` first, then saved with `CDS_UPDATEREGISTRY`). Model names,
//! the GDI device name of each path, and HDR ("advanced color") come from the display
//! configuration API. Callers that change a mode must offer to undo it (Settings keeps the old
//! mode and reverts unless the user confirms), as Windows does.
//!
//! Scale is read only: Windows has no documented API to set a monitor's scale. One scale for
//! all displays (Windows 7's custom size, Windows 11's "Custom scaling") is documented as the
//! values `Win8DpiScaling` and `LogPixels` of `HKCU\Control Panel\Desktop`, which count from
//! the next sign-in.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumdisplaysettingsexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-changedisplaysettingsexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-enumdisplaydevicesw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-displayconfiggetdeviceinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-displayconfigsetdeviceinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_get_advanced_color_info>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_set_advanced_color_state>
//! - <https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/dpi-related-apis-and-registry-settings>

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE,
    DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, DISPLAYCONFIG_TARGET_PREFERRED_MODE,
    DISPLAYCONFIG_TOPOLOGY_CLONE, DISPLAYCONFIG_TOPOLOGY_EXTEND, DISPLAYCONFIG_TOPOLOGY_EXTERNAL,
    DISPLAYCONFIG_TOPOLOGY_ID, DISPLAYCONFIG_TOPOLOGY_INTERNAL,
    DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY, DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_DATABASE_CURRENT, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    SDC_APPLY, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND, SDC_TOPOLOGY_EXTERNAL,
    SDC_TOPOLOGY_INTERNAL, SDC_USE_DATABASE_CURRENT, SetDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID, POINTL};
use windows::Win32::Graphics::Gdi::{
    CDS_NORESET, CDS_SET_PRIMARY, CDS_TEST, CDS_TYPE, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW,
    DEVMODE_DISPLAY_ORIENTATION, DEVMODEW, DISP_CHANGE, DISP_CHANGE_BADDUALVIEW,
    DISP_CHANGE_BADFLAGS, DISP_CHANGE_BADMODE, DISP_CHANGE_BADPARAM, DISP_CHANGE_FAILED,
    DISP_CHANGE_NOTUPDATED, DISP_CHANGE_RESTART, DISP_CHANGE_SUCCESSFUL,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW,
    DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION,
    ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, ENUM_DISPLAY_SETTINGS_MODE,
    EnumDisplayDevicesW, EnumDisplaySettingsExW,
};
use windows::core::PCWSTR;

/// A display mode as offered to users: size in pixels and refresh rate in whole hertz, as
/// `DEVMODEW` reports them (59.94 Hz modes read as 59).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

/// Rotation of the picture. `Portrait` is the landscape picture turned 90° clockwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Landscape,
    Portrait,
    LandscapeFlipped,
    PortraitFlipped,
}

impl Orientation {
    pub const ALL: [Orientation; 4] = [
        Orientation::Landscape,
        Orientation::Portrait,
        Orientation::LandscapeFlipped,
        Orientation::PortraitFlipped,
    ];

    fn from_dmdo(v: u32) -> Self {
        match v {
            1 => Orientation::Portrait,
            2 => Orientation::LandscapeFlipped,
            3 => Orientation::PortraitFlipped,
            _ => Orientation::Landscape,
        }
    }

    fn dmdo(self) -> u32 {
        match self {
            Orientation::Landscape => 0,
            Orientation::Portrait => 1,
            Orientation::LandscapeFlipped => 2,
            Orientation::PortraitFlipped => 3,
        }
    }

    /// Whether the picture is taller than wide (width and height swap).
    pub fn rotated(self) -> bool {
        matches!(self, Orientation::Portrait | Orientation::PortraitFlipped)
    }
}

/// HDR state of a display path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hdr {
    pub supported: bool,
    pub enabled: bool,
    adapter: LUID,
    target: u32,
}

/// One display attached to the desktop.
#[derive(Clone, Debug)]
pub struct Output {
    /// GDI device name ("\\.\DISPLAY1"): pass to the setters.
    pub device: String,
    /// The monitor's own name (EDID), or the adapter's description when it reports none.
    pub name: String,
    pub primary: bool,
    /// The mode it runs at, width and height as the desktop sees them (swapped when rotated).
    pub current: Mode,
    pub orientation: Orientation,
    pub position: (i32, i32),
    /// The size it is made for, as the desktop would see it: what there is may be larger, where
    /// the graphics driver shrinks a bigger picture.
    pub made_for: Option<(u32, u32)>,
    /// Every mode it offers at the current orientation, largest first, without duplicates.
    pub modes: Vec<Mode>,
    /// `None` when the display configuration does not answer for this display.
    pub hdr: Option<Hdr>,
    /// Scale in percent (100, 125, 150 ...), read only.
    pub scale: u32,
}

/// The effective scale of the monitor at a desktop point, in percent.
fn scale_at(x: i32, y: i32) -> u32 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    // SAFETY: plain lookups; the monitor handle needs no release; out-pointers are locals.
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (0u32, 0u32);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            (dx * 100).div_ceil(96)
        } else {
            100
        }
    }
}

fn utf16_until_nul(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

fn devmode() -> DEVMODEW {
    DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    }
}

/// The current settings of a display, as a DEVMODEW to modify and pass back.
fn current_devmode(device: &[u16]) -> Option<DEVMODEW> {
    let mut dm = devmode();
    // SAFETY: NUL-terminated device name; `dm` has its size set.
    unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(device.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut dm,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    }
    .as_bool()
    .then_some(dm)
}

/// Per-path details from the display configuration API, keyed by GDI device name.
struct PathInfo {
    gdi: String,
    friendly: String,
    hdr: Option<Hdr>,
    made_for: Option<(u32, u32)>,
}

fn active_paths() -> Vec<PathInfo> {
    query_paths()
        .iter()
        .map(|p| PathInfo {
            gdi: gdi_name(p),
            friendly: target_name(p).0,
            hdr: hdr_of(p),
            made_for: made_for(p),
        })
        .collect()
}

fn query_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    let (mut np, mut nm) = (0u32, 0u32);
    // SAFETY: out-pointers are locals.
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) }
        != ERROR_SUCCESS
    {
        return Vec::new();
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    // SAFETY: the arrays hold the counts passed.
    if unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
    } != ERROR_SUCCESS
    {
        return Vec::new();
    }
    paths.truncate(np as usize);
    paths
}

/// `\\.\DISPLAY1`.
fn gdi_name(p: &DISPLAYCONFIG_PATH_INFO) -> String {
    let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    src.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    src.header.adapterId = p.sourceInfo.adapterId;
    src.header.id = p.sourceInfo.id;
    // SAFETY: a complete request packet of the size it states.
    match unsafe { DisplayConfigGetDeviceInfo(&mut src.header) } {
        0 => utf16_until_nul(&src.viewGdiDeviceName),
        _ => String::new(),
    }
}

/// The monitor's own name, and how it is connected.
fn target_name(p: &DISPLAYCONFIG_PATH_INFO) -> (String, DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
    name.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
    name.header.adapterId = p.targetInfo.adapterId;
    name.header.id = p.targetInfo.id;
    // SAFETY: a complete request packet of the size it states.
    match unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } {
        0 => (
            utf16_until_nul(&name.monitorFriendlyDeviceName),
            name.outputTechnology,
        ),
        _ => (String::new(), p.targetInfo.outputTechnology),
    }
}

/// The mode a display asks for.
/// <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_target_preferred_mode>
fn made_for(p: &DISPLAYCONFIG_PATH_INFO) -> Option<(u32, u32)> {
    let mut mode = DISPLAYCONFIG_TARGET_PREFERRED_MODE::default();
    mode.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_PREFERRED_MODE;
    mode.header.size = size_of::<DISPLAYCONFIG_TARGET_PREFERRED_MODE>() as u32;
    mode.header.adapterId = p.targetInfo.adapterId;
    mode.header.id = p.targetInfo.id;
    // SAFETY: a complete request packet of the size it states.
    let said = unsafe { DisplayConfigGetDeviceInfo(&mut mode.header) } == 0;
    (said && mode.width > 0 && mode.height > 0).then_some((mode.width, mode.height))
}

fn hdr_of(p: &DISPLAYCONFIG_PATH_INFO) -> Option<Hdr> {
    let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
    color.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
    color.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
    color.header.adapterId = p.targetInfo.adapterId;
    color.header.id = p.targetInfo.id;
    // SAFETY: a complete request packet of the size it states.
    if unsafe { DisplayConfigGetDeviceInfo(&mut color.header) } != 0 {
        return None;
    }
    // SAFETY: the union is plain bits read as its `value`; bit 0 is advancedColorSupported and
    // bit 1 advancedColorEnabled (documented layout).
    let v = unsafe { color.Anonymous.value };
    Some(Hdr {
        supported: v & 1 != 0,
        enabled: v & 2 != 0,
        adapter: p.targetInfo.adapterId,
        target: p.targetInfo.id,
    })
}

/// What else there is to know of a display.
#[derive(Clone, Debug)]
pub struct About {
    /// `\\.\DISPLAY1`.
    pub device: String,
    /// "HDMI".
    pub connection: &'static str,
    /// A laptop's own.
    pub built_in: bool,
    /// The exact refresh rate.
    pub hz: f64,
    /// HDR is on.
    pub hdr: bool,
    /// How bright ordinary white is in HDR, in nits.
    pub white_nits: Option<u32>,
    pub(crate) adapter: LUID,
    pub(crate) source: u32,
}

/// - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_video_output_technology>
/// - <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_sdr_white_level>
pub fn about() -> Vec<About> {
    query_paths()
        .iter()
        .map(|p| {
            let (connection, built_in) = connection(target_name(p).1.0);
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            white.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
            white.header.adapterId = p.targetInfo.adapterId;
            white.header.id = p.targetInfo.id;
            // SAFETY: a complete request packet of the size it states.
            let said = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0;
            let rate = p.targetInfo.refreshRate;
            let hdr = hdr_of(p).is_some_and(|h| h.enabled);
            About {
                device: gdi_name(p),
                connection,
                built_in,
                hz: f64::from(rate.Numerator) / f64::from(rate.Denominator.max(1)),
                hdr,
                // In thousandths of 80 nits.
                white_nits: (said && hdr).then_some(white.SDRWhiteLevel * 80 / 1000),
                adapter: p.sourceInfo.adapterId,
                source: p.sourceInfo.id,
            }
        })
        .collect()
}

/// What a connection is called, and whether it is inside a laptop.
fn connection(technology: i32) -> (&'static str, bool) {
    match technology {
        0 => ("VGA", false),
        1..=3 => ("Analog TV", false),
        4 => ("DVI", false),
        5 => ("HDMI", false),
        6 => ("Built in (LVDS)", true),
        9 => ("SDI", false),
        10 => ("DisplayPort", false),
        11 => ("Built in (DisplayPort)", true),
        12 => ("UDI", false),
        13 => ("Built in (UDI)", true),
        15 => ("Wireless (Miracast)", false),
        16 => ("USB or network", false),
        17 => ("Virtual", false),
        18 => ("USB-C (DisplayPort)", false),
        i32::MIN => ("Built in", true),
        _ => ("Unknown", false),
    }
}

/// The registry key of a display's monitor, by which color profiles know it.
pub(crate) fn device_key(device: &str) -> Option<String> {
    let w = crate::wide(device);
    let mut dd = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // SAFETY: a NUL-terminated name; `dd` has its size set.
    unsafe { EnumDisplayDevicesW(PCWSTR(w.as_ptr()), 0, &mut dd, 0) }
        .as_bool()
        .then(|| utf16_until_nul(&dd.DeviceKey))
        .filter(|k| !k.is_empty())
}

/// Looks for displays again, as if one had just been plugged in, and uses those there are as
/// they were used last.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setdisplayconfig>
pub fn detect() -> crate::Result<()> {
    crate::devices::rescan()?;
    let flags = SDC_APPLY | SDC_USE_DATABASE_CURRENT;
    // SAFETY: no paths or modes: those of the database are used, as documented.
    match unsafe { SetDisplayConfig(None, None, flags) } {
        0 => Ok(()),
        e => Err(windows::Win32::Foundation::WIN32_ERROR(e as u32)
            .to_hresult()
            .into()),
    }
}

/// Device names ("\\\\.\\DISPLAY1") of the displays attached to the desktop.
pub fn device_names() -> Vec<String> {
    let mut v = Vec::new();
    for i in 0.. {
        let mut dd = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: `dd` has its size set; adapters are enumerated by index until it fails.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut dd, 0) }.as_bool() {
            break;
        }
        if dd.StateFlags.0 & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP.0 != 0 {
            v.push(utf16_until_nul(&dd.DeviceName));
        }
    }
    v
}

/// Displays attached to the desktop, the main one first.
pub fn outputs() -> Vec<Output> {
    let paths = active_paths();
    let mut out = Vec::new();
    for i in 0.. {
        let mut dd = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: `dd` has its size set; adapters are enumerated by index until it fails.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), i, &mut dd, 0) }.as_bool() {
            break;
        }
        if dd.StateFlags.0 & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP.0 == 0 {
            continue;
        }
        let device = utf16_until_nul(&dd.DeviceName);
        let wide = crate::wide(&device);
        let Some(cur) = current_devmode(&wide) else {
            continue;
        };
        // SAFETY: for displays the position and orientation member of the union is valid.
        let (pos, dmdo) = unsafe {
            let a = cur.Anonymous1.Anonymous2;
            (a.dmPosition, a.dmDisplayOrientation.0)
        };
        let orientation = Orientation::from_dmdo(dmdo);
        let mut modes = Vec::new();
        for m in 0.. {
            let mut dm = devmode();
            // SAFETY: as in `current_devmode`; modes are enumerated by index until it fails.
            if !unsafe {
                EnumDisplaySettingsExW(
                    PCWSTR(wide.as_ptr()),
                    ENUM_DISPLAY_SETTINGS_MODE(m),
                    &mut dm,
                    ENUM_DISPLAY_SETTINGS_FLAGS(0),
                )
            }
            .as_bool()
            {
                break;
            }
            if dm.dmBitsPerPel < 32 {
                continue;
            }
            // Modes are listed in the panel's own orientation; show them as the desktop
            // would see them at the current rotation.
            let (w, h) = if orientation.rotated() {
                (dm.dmPelsHeight, dm.dmPelsWidth)
            } else {
                (dm.dmPelsWidth, dm.dmPelsHeight)
            };
            modes.push(Mode {
                width: w,
                height: h,
                hz: dm.dmDisplayFrequency,
            });
        }
        modes.sort_by(|a, b| b.cmp(a));
        modes.dedup();
        let path = paths.iter().find(|p| p.gdi.eq_ignore_ascii_case(&device));
        let name = path
            .map(|p| p.friendly.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| utf16_until_nul(&dd.DeviceString));
        out.push(Output {
            primary: dd.StateFlags.0 & DISPLAY_DEVICE_PRIMARY_DEVICE.0 != 0,
            name,
            current: Mode {
                width: cur.dmPelsWidth,
                height: cur.dmPelsHeight,
                hz: cur.dmDisplayFrequency,
            },
            orientation,
            position: (pos.x, pos.y),
            modes,
            hdr: path.and_then(|p| p.hdr),
            made_for: path
                .and_then(|p| p.made_for)
                .map(|(w, h)| match orientation.rotated() {
                    true => (h, w),
                    false => (w, h),
                }),
            scale: scale_at(pos.x, pos.y),
            device,
        });
    }
    out.sort_by_key(|o| (!o.primary, o.position.0, o.position.1));
    out
}

/// HDR state of each active display that reports one, keyed by the display's top-left corner
/// on the virtual screen (a monitor rectangle's `left`, `top`). Cheaper than [`outputs`]: no
/// mode list is read.
pub fn hdr_at_positions() -> Vec<((i32, i32), Hdr)> {
    active_paths()
        .into_iter()
        .filter_map(|p| {
            let hdr = p.hdr?;
            let cur = current_devmode(&crate::wide(&p.gdi))?;
            // SAFETY: for displays the position and orientation member of the union is valid.
            let pos = unsafe { cur.Anonymous1.Anonymous2.dmPosition };
            Some(((pos.x, pos.y), hdr))
        })
        .collect()
}

/// A `DISP_CHANGE_*` result as an error users can read.
fn disp_result(r: DISP_CHANGE) -> crate::Result<()> {
    let text = match r {
        DISP_CHANGE_SUCCESSFUL => return Ok(()),
        DISP_CHANGE_RESTART => "Windows needs a restart to use this mode",
        DISP_CHANGE_BADMODE => "this display does not support that mode",
        DISP_CHANGE_FAILED => "the graphics driver could not set that mode",
        DISP_CHANGE_NOTUPDATED => "the setting could not be saved",
        DISP_CHANGE_BADFLAGS | DISP_CHANGE_BADPARAM => "the request was not valid",
        DISP_CHANGE_BADDUALVIEW => "the display is part of a DualView setup",
        _ => "the display settings could not be changed",
    };
    Err(crate::Error::new(
        windows::core::HRESULT(0x8000_4005_u32 as i32), // E_FAIL
        text,
    ))
}

/// Changes a display's mode and orientation, and saves it for this user. The mode's width and
/// height are as the desktop sees them at `orientation`. Tested with `CDS_TEST` first, so a
/// mode the driver rejects changes nothing.
pub fn set_mode(device: &str, mode: Mode, orientation: Orientation) -> crate::Result<()> {
    let wide = crate::wide(device);
    let mut dm = current_devmode(&wide).ok_or_else(crate::Error::from_thread)?;
    dm.dmPelsWidth = mode.width;
    dm.dmPelsHeight = mode.height;
    dm.dmDisplayFrequency = mode.hz;
    // For displays the position and orientation member of the union is the one used.
    dm.Anonymous1.Anonymous2.dmDisplayOrientation = DEVMODE_DISPLAY_ORIENTATION(orientation.dmdo());
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_DISPLAYORIENTATION;
    for flags in [CDS_TEST, CDS_UPDATEREGISTRY] {
        // SAFETY: NUL-terminated device name; `dm` is a complete DEVMODEW from the system.
        disp_result(unsafe {
            ChangeDisplaySettingsExW(PCWSTR(wide.as_ptr()), Some(&dm), None, flags, None)
        })?;
    }
    Ok(())
}

/// Makes `device` the main display: it moves to (0, 0) and every other display keeps its
/// place relative to it. All changes are staged (`CDS_NORESET`) and applied together.
pub fn set_primary(device: &str) -> crate::Result<()> {
    let all = outputs();
    let target = all
        .iter()
        .find(|o| o.device.eq_ignore_ascii_case(device))
        .ok_or_else(crate::Error::empty)?;
    let (dx, dy) = target.position;
    for o in &all {
        let wide = crate::wide(&o.device);
        let mut dm = current_devmode(&wide).ok_or_else(crate::Error::from_thread)?;
        dm.Anonymous1.Anonymous2.dmPosition = POINTL {
            x: o.position.0 - dx,
            y: o.position.1 - dy,
        };
        dm.dmFields = DM_POSITION;
        let mut flags = CDS_TYPE(CDS_UPDATEREGISTRY.0 | CDS_NORESET.0);
        if o.device.eq_ignore_ascii_case(device) {
            flags = CDS_TYPE(flags.0 | CDS_SET_PRIMARY.0);
        }
        // SAFETY: as in `set_mode`.
        disp_result(unsafe {
            ChangeDisplaySettingsExW(PCWSTR(wide.as_ptr()), Some(&dm), None, flags, None)
        })?;
    }
    // SAFETY: no device and no mode: applies the staged changes (documented usage).
    disp_result(unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) })
}

/// How more than one display is used, as Win+P offers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Project {
    /// Only the first one (a laptop's own).
    First,
    /// The same on each.
    Duplicate,
    Extend,
    /// Only the second one.
    Second,
}

impl Project {
    pub const ALL: [Project; 4] = [
        Project::First,
        Project::Duplicate,
        Project::Extend,
        Project::Second,
    ];

    fn id(self) -> DISPLAYCONFIG_TOPOLOGY_ID {
        match self {
            Project::First => DISPLAYCONFIG_TOPOLOGY_INTERNAL,
            Project::Duplicate => DISPLAYCONFIG_TOPOLOGY_CLONE,
            Project::Extend => DISPLAYCONFIG_TOPOLOGY_EXTEND,
            Project::Second => DISPLAYCONFIG_TOPOLOGY_EXTERNAL,
        }
    }
}

/// How the displays are used now; `None` when Windows doesn't say.
pub fn project() -> Option<Project> {
    let (mut np, mut nm) = (0u32, 0u32);
    let mut id = DISPLAYCONFIG_TOPOLOGY_ID::default();
    // SAFETY: the arrays hold the counts asked for first; out-pointers are locals.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT, &mut np, &mut nm) != ERROR_SUCCESS {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        let r = QueryDisplayConfig(
            QDC_DATABASE_CURRENT,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            Some(&mut id),
        );
        if r != ERROR_SUCCESS {
            return None;
        }
    }
    Project::ALL.into_iter().find(|p| p.id() == id)
}

/// Uses the displays another way, with the resolutions Windows remembers for it.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setdisplayconfig>
pub fn set_project(p: Project) -> crate::Result<()> {
    let topology = match p {
        Project::First => SDC_TOPOLOGY_INTERNAL,
        Project::Duplicate => SDC_TOPOLOGY_CLONE,
        Project::Extend => SDC_TOPOLOGY_EXTEND,
        Project::Second => SDC_TOPOLOGY_EXTERNAL,
    };
    // SAFETY: no paths or modes: those of the database are used, as documented.
    match unsafe { SetDisplayConfig(None, None, topology | SDC_APPLY) } {
        0 => Ok(()),
        e => Err(windows::Win32::Foundation::WIN32_ERROR(e as u32)
            .to_hresult()
            .into()),
    }
}

/// Turns HDR on or off for a display that supports it.
pub fn set_hdr(hdr: &Hdr, on: bool) -> crate::Result<()> {
    let mut s = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE::default();
    s.header.r#type = DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE;
    s.header.size = size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32;
    s.header.adapterId = hdr.adapter;
    s.header.id = hdr.target;
    s.Anonymous.value = on as u32; // bit 0: enableAdvancedColor
    // SAFETY: a complete set packet of the size it states.
    let r = unsafe { DisplayConfigSetDeviceInfo(&s.header) };
    if r == 0 {
        Ok(())
    } else {
        Err(windows::Win32::Foundation::WIN32_ERROR(r as u32)
            .to_hresult()
            .into())
    }
}

/// Refresh rates offered at a size, highest first.
pub fn rates_at(modes: &[Mode], width: u32, height: u32) -> Vec<u32> {
    let mut v: Vec<u32> = modes
        .iter()
        .filter(|m| m.width == width && m.height == height)
        .map(|m| m.hz)
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.dedup();
    v
}

impl Output {
    /// The size to recommend: the one it is made for, or else the largest.
    pub fn recommended(&self) -> Option<(u32, u32)> {
        let all = sizes(&self.modes);
        let own = self.made_for.filter(|s| all.contains(s));
        own.or(all.first().copied())
    }
}

// --- One scale for all displays ----------------------------------------------------------------

const DESKTOP: &str = r"Control Panel\Desktop";
/// The scales Windows allows for all displays, in percent.
pub const ONE_SCALE: (u32, u32) = (100, 500);

/// `LogPixels` of a scale in percent, and back. (Pure; unit tested.)
pub fn log_pixels(percent: u32) -> u32 {
    (percent.clamp(ONE_SCALE.0, ONE_SCALE.1) * 96 + 50) / 100
}

pub fn percent_of(log_pixels: u32) -> u32 {
    let p = (u64::from(log_pixels) * 100 + 48) / 96;
    u32::try_from(p).unwrap_or(u32::MAX)
}

/// The scale of all displays from the next sign-in, in percent; `None`: each display has its
/// own (Windows' way since 8.1).
pub fn one_scale() -> Option<u32> {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let dword = |name| crate::sysinfo::reg_dword(HKEY_CURRENT_USER, DESKTOP, name);
    if dword("Win8DpiScaling")? != 1 {
        return None;
    }
    Some(percent_of(
        dword("LogPixels").filter(|p| *p > 0).unwrap_or(96),
    ))
}

/// One scale for all displays from the next sign-in, or each its own (`None`).
pub fn set_one_scale(percent: Option<u32>) -> crate::Result<()> {
    match percent {
        Some(p) => {
            crate::userreg::set_dword(DESKTOP, "LogPixels", log_pixels(p))?;
            crate::userreg::set_dword(DESKTOP, "Win8DpiScaling", 1)
        }
        None => {
            crate::userreg::set_dword(DESKTOP, "Win8DpiScaling", 0)?;
            crate::userreg::delete(DESKTOP, "LogPixels")
        }
    }
}

/// Sizes offered, largest first.
pub fn sizes(modes: &[Mode]) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = modes.iter().map(|m| (m.width, m.height)).collect();
    v.sort_unstable_by_key(|&(w, h)| std::cmp::Reverse((w * h, w)));
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::{Mode, ONE_SCALE, Orientation, log_pixels, percent_of, rates_at, sizes};

    #[test]
    fn one_scale_in_log_pixels() {
        assert_eq!(log_pixels(100), 96);
        assert_eq!(log_pixels(125), 120);
        assert_eq!(log_pixels(150), 144);
        assert_eq!(log_pixels(200), 192);
        assert_eq!(log_pixels(50), 96);
        assert_eq!(log_pixels(900), 480);
        for p in (ONE_SCALE.0..=ONE_SCALE.1).step_by(5) {
            assert_eq!(percent_of(log_pixels(p)), p);
        }
        assert_eq!(percent_of(0), 0);
        // Whatever another program wrote there: no overflow.
        assert_eq!(percent_of(u32::MAX), u32::MAX);
    }

    fn m(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz }
    }

    #[test]
    fn sizes_and_rates_are_sorted_and_unique() {
        let modes = [
            m(1920, 1080, 60),
            m(2560, 1440, 60),
            m(2560, 1440, 165),
            m(1920, 1080, 144),
            m(2560, 1440, 165),
            m(1280, 1024, 60),
        ];
        assert_eq!(sizes(&modes), [(2560, 1440), (1920, 1080), (1280, 1024)]);
        assert_eq!(rates_at(&modes, 2560, 1440), [165, 60]);
        assert!(rates_at(&modes, 800, 600).is_empty());
    }

    #[test]
    fn says_what_displays_are() {
        assert_eq!(super::connection(5), ("HDMI", false));
        assert!(super::connection(i32::MIN).1 && super::connection(11).1);
        let all = super::about();
        assert!(all.iter().all(|a| a.hz >= 0.0));
    }

    #[test]
    fn orientation_round_trips() {
        for o in Orientation::ALL {
            assert_eq!(Orientation::from_dmdo(o.dmdo()), o);
        }
        assert!(Orientation::Portrait.rotated() && !Orientation::LandscapeFlipped.rotated());
    }

    /// Reads this PC's displays (machine dependent, changes nothing).
    #[test]
    #[ignore]
    fn lists_displays() {
        for o in super::outputs() {
            println!(
                "{} {} primary={} {:?} {:?} at {:?}, {} modes, hdr {:?}, {}%",
                o.device,
                o.name,
                o.primary,
                o.current,
                o.orientation,
                o.position,
                o.modes.len(),
                o.hdr.map(|h| (h.supported, h.enabled)),
                o.scale
            );
            println!(
                "  sizes {:?}",
                &sizes(&o.modes)[..sizes(&o.modes).len().min(6)]
            );
            println!(
                "  rates at current {:?}",
                rates_at(&o.modes, o.current.width, o.current.height)
            );
        }
        for (pos, h) in super::hdr_at_positions() {
            println!(
                "hdr at {pos:?}: supported={} enabled={}",
                h.supported, h.enabled
            );
        }
    }
}
