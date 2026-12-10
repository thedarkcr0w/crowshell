//! Displays: what the panel says about itself (its EDID, which Windows keeps in the device's
//! registry key) and how the graphics card drives it now (DXGI: color space, gamut, bits).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_6/ns-dxgi1_6-dxgi_output_desc1>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/display/overriding-monitor-edids>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/setupapi/nf-setupapi-setupdiopendevregkey>
//! - VESA E-EDID and CTA-861, for the layout

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DICS_FLAG_GLOBAL, DIREG_DEV, SP_DEVINFO_DATA, SetupDiCreateDeviceInfoList,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiOpenDevRegKey,
    SetupDiOpenDeviceInterfaceW,
};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
use windows::Win32::System::Registry::{KEY_READ, RegCloseKey, RegQueryValueExW};
use windows::core::{Interface, PCWSTR, w};

/// What the panel says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edid {
    pub name: String,
    /// The three-letter maker code ("SAM", "GSM").
    pub maker: String,
    pub year: u32,
    /// Picture size, centimeters.
    pub size_cm: Option<(u32, u32)>,
    /// Refresh rates it accepts, hertz, and whether anything between them (variable refresh).
    pub range_hz: Option<(u32, u32)>,
    pub continuous: bool,
    /// The panel takes an HDR10 (PQ) picture.
    pub hdr10: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Display {
    /// `\\.\DISPLAY1`.
    pub device: String,
    pub primary: bool,
    pub width: u32,
    pub height: u32,
    pub bits: u32,
    /// HDR is on now.
    pub hdr_on: bool,
    /// Primaries (red, green, blue; x and y) as Windows drives the panel.
    pub primaries: [[f32; 2]; 3],
    pub max_nits: f32,
    pub full_frame_nits: f32,
    pub min_nits: f32,
    pub edid: Option<Edid>,
}

/// The area of a gamut against sRGB's, percent.
pub fn gamut_of_srgb(p: &[[f32; 2]; 3]) -> f32 {
    let area = |p: &[[f32; 2]; 3]| {
        ((p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]))
            .abs()
            / 2.0
    };
    area(p) / area(&[[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]]) * 100.0
}

/// Reads an EDID block and its extensions.
pub fn parse_edid(b: &[u8]) -> Option<Edid> {
    if b.len() < 128 || b[..8] != [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0] {
        return None;
    }
    let id = u16::from_be_bytes([b[8], b[9]]);
    let letter = |v: u16| (b'A' + ((v & 31) as u8).saturating_sub(1)) as char;
    let mut e = Edid {
        maker: [letter(id >> 10), letter(id >> 5), letter(id)]
            .iter()
            .collect(),
        year: 1990 + b[17] as u32,
        size_cm: (b[21] > 0 && b[22] > 0).then_some((b[21] as u32, b[22] as u32)),
        continuous: b[24] & 1 != 0,
        ..Default::default()
    };
    for d in b[54..126].as_chunks::<18>().0 {
        if d[..3] != [0, 0, 0] {
            continue; // a timing
        }
        match d[3] {
            0xFC => {
                e.name = d[5..]
                    .iter()
                    .take_while(|&&c| c != b'\n' && c != 0)
                    .map(|&c| c as char)
                    .collect::<String>()
                    .trim()
                    .to_string();
            }
            0xFD => {
                // Rates above 255 Hz are written less 255, marked in byte 4.
                let (lo, hi) = (
                    d[5] as u32 + if d[4] & 1 != 0 { 255 } else { 0 },
                    d[6] as u32 + if d[4] & 2 != 0 { 255 } else { 0 },
                );
                if lo > 0 && hi >= lo {
                    e.range_hz = Some((lo, hi));
                }
            }
            _ => {}
        }
    }
    // CTA-861 extensions: the HDR static metadata block says which curves the panel takes.
    for x in b[128..].as_chunks::<128>().0 {
        if x[0] != 2 {
            continue;
        }
        let end = (x[2] as usize).min(127);
        let mut i = 4;
        while i < end {
            let (tag, len) = (x[i] >> 5, (x[i] & 31) as usize);
            let Some(block) = x.get(i + 1..i + 1 + len) else {
                break;
            };
            if tag == 7 && block.first() == Some(&6) && block.get(1).is_some_and(|f| f & 4 != 0) {
                e.hdr10 = true;
            }
            i += 1 + len;
        }
    }
    Some(e)
}

/// The EDID Windows keeps for a monitor interface path.
fn edid_of(interface: &str) -> Option<Edid> {
    let path = crate::wide(interface);
    // SAFETY: an empty list, destroyed below.
    let list = unsafe { SetupDiCreateDeviceInfoList(None, None) }.ok()?;
    let read = || -> Option<Vec<u8>> {
        // SAFETY: a live list and a NUL-terminated path.
        unsafe { SetupDiOpenDeviceInterfaceW(list, PCWSTR(path.as_ptr()), 0, None) }.ok()?;
        let mut d = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: the list holds the device just opened; `d` has its size set.
        unsafe { SetupDiEnumDeviceInfo(list, 0, &mut d) }.ok()?;
        // SAFETY: opened for reading; closed below.
        let key =
            unsafe { SetupDiOpenDevRegKey(list, &d, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, KEY_READ.0) }
                .ok()?;
        let mut buf = vec![0u8; 1024];
        let mut size = buf.len() as u32;
        // SAFETY: an open key; the buffer and its size are passed together.
        let r = unsafe {
            RegQueryValueExW(
                key,
                w!("EDID"),
                None,
                None,
                Some(buf.as_mut_ptr()),
                Some(&mut size),
            )
        };
        // SAFETY: the key opened above, closed once.
        let _ = unsafe { RegCloseKey(key) };
        (r == ERROR_SUCCESS).then(|| {
            buf.truncate(size as usize);
            buf
        })
    };
    let bytes = read();
    // SAFETY: the list made above, released once.
    let _ = unsafe { SetupDiDestroyDeviceInfoList(list) };
    parse_edid(&bytes?)
}

/// The monitor interface path behind a GDI display name.
fn interface_of(device: &str) -> Option<String> {
    let name = crate::wide(device);
    let mut d = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
    // SAFETY: a NUL-terminated name; `d` has its size set.
    let ok = unsafe {
        EnumDisplayDevicesW(
            PCWSTR(name.as_ptr()),
            0,
            &mut d,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
    };
    let n = d.DeviceID.iter().position(|&c| c == 0)?;
    (ok.as_bool() && n > 0).then(|| String::from_utf16_lossy(&d.DeviceID[..n]))
}

/// Every display attached to the desktop, the main one first.
pub fn list() -> Vec<Display> {
    // SAFETY: plain factory creation.
    let Ok(f) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for a in 0.. {
        // SAFETY: enumeration ends with an error.
        let Ok(adapter) = (unsafe { f.EnumAdapters1(a) }) else {
            break;
        };
        for o in 0.. {
            // SAFETY: as above.
            let Ok(output) = (unsafe { adapter.EnumOutputs(o) }) else {
                break;
            };
            let Ok(output) = output.cast::<IDXGIOutput6>() else {
                continue;
            };
            // SAFETY: a live output.
            let Ok(d) = (unsafe { output.GetDesc1() }) else {
                continue;
            };
            let n = d.DeviceName.iter().position(|&c| c == 0).unwrap_or(32);
            let device = String::from_utf16_lossy(&d.DeviceName[..n]);
            if out.iter().any(|x: &Display| x.device == device) {
                continue;
            }
            let r = d.DesktopCoordinates;
            out.push(Display {
                primary: r.left == 0 && r.top == 0,
                width: (r.right - r.left).max(0) as u32,
                height: (r.bottom - r.top).max(0) as u32,
                bits: d.BitsPerColor,
                // DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                hdr_on: d.ColorSpace.0 == 12,
                primaries: [d.RedPrimary, d.GreenPrimary, d.BluePrimary],
                max_nits: d.MaxLuminance,
                full_frame_nits: d.MaxFullFrameLuminance,
                min_nits: d.MinLuminance,
                edid: interface_of(&device).and_then(|i| edid_of(&i)),
                device,
            });
        }
    }
    out.sort_by_key(|d| !d.primary);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_edid() {
        let mut b = vec![0u8; 256];
        b[..8].copy_from_slice(&[0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0]);
        // "GSM": 7, 19, 13
        b[8..10].copy_from_slice(&((7u16 << 10) | (19 << 5) | 13).to_be_bytes());
        b[17] = 33;
        (b[21], b[22], b[24]) = (60, 34, 1);
        b[54..59].copy_from_slice(&[0, 0, 0, 0xFC, 0]);
        b[59..66].copy_from_slice(b"TV 42\n ");
        b[72..79].copy_from_slice(&[0, 0, 0, 0xFD, 2, 48, 225]);
        b[128] = 2;
        b[130] = 8;
        b[132..135].copy_from_slice(&[(7 << 5) | 2, 6, 5]);
        let e = parse_edid(&b).unwrap();
        assert_eq!((e.maker.as_str(), e.name.as_str()), ("GSM", "TV 42"));
        assert_eq!((e.year, e.size_cm), (2023, Some((60, 34))));
        assert_eq!((e.range_hz, e.continuous), (Some((48, 480)), true));
        assert!(e.hdr10);
        assert_eq!(parse_edid(&b[..100]), None);
    }

    #[test]
    fn gamut_against_srgb() {
        let srgb = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
        assert!((gamut_of_srgb(&srgb) - 100.0).abs() < 0.01);
        let p3 = [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06]];
        assert!((gamut_of_srgb(&p3) - 135.7).abs() < 1.0);
    }

    #[test]
    fn lists_this_pcs_displays() {
        for d in list() {
            eprintln!("{d:?}");
        }
    }

    /// Whatever a monitor says.
    #[test]
    fn a_damaged_edid_does_no_harm() {
        let mut b = vec![0u8; 256];
        b[..8].copy_from_slice(&[0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0]);
        b[57] = 0xFC;
        b[59..62].copy_from_slice(b"TV ");
        (b[75], b[77], b[78]) = (0xFD, 48, 144);
        b[128..136].copy_from_slice(&[2, 3, 20, 0, 0xE3, 6, 4, 1]);
        crate::fuzz::feed(800, &[&b], |b| drop(parse_edid(b)));
    }
}
