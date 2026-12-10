//! Lights that follow the HID Lighting and Illumination standard ("LampArray", the one behind
//! Windows' Dynamic Lighting): reading what they are and setting their colors.
//!
//! - HID Usage Tables 1.4, page 0x59: <https://www.usb.org/sites/default/files/hut1_4.pdf>
//! - Microsoft's reference report descriptor, which devices use:
//!   <https://github.com/microsoft/ArduinoHidForWindows/blob/main/src/LampArrayReportDescriptor.h>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidsdi/nf-hidsdi-hidd_setfeature>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidpi/nf-hidpi-hidp_getvaluecaps>
//!
//! This is the only place CrowShell writes to a HID device, and [`LampArray::open`] only opens
//! devices that say they follow the standard and whose reports have the standard's layout.
//! The standard's reports are not kept by the device: what they set is gone when it restarts.

use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidD_GetFeature, HidD_SetFeature,
    HidP_Feature, HidP_GetCaps, HidP_GetValueCaps, PHIDP_PREPARSED_DATA,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
use windows::core::PCWSTR;

use crate::hid::{self, Device, Handle};

const PAGE: u16 = 0x59;
/// The usage of the device, and of its report collections.
const LAMP_ARRAY: u16 = 0x01;
const ATTRIBUTES: u16 = 0x02;
const LAMP_RESPONSE: u16 = 0x22;
const MULTI_UPDATE: u16 = 0x50;
const RANGE_UPDATE: u16 = 0x60;
const CONTROL: u16 = 0x70;

/// Bytes of the longest report (the multi update), with the report id.
const FEATURE_LEN: usize = 51;
/// Lights in one multi update.
const BATCH: usize = 8;
/// "The update is complete": the device shows everything sent up to here.
const COMPLETE: u8 = 1;

pub type Rgb = (u8, u8, u8);

/// What a LampArray says about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    pub lamps: u16,
    /// Width, height, depth in micrometers.
    pub size: (u32, u32, u32),
    /// 1 keyboard, 2 mouse, 3 game controller, 4 peripheral, 5 scene, 6 notification,
    /// 7 chassis, 8 wearable, 9 furniture, 10 art.
    pub kind: u32,
    /// The shortest time between two updates, in microseconds.
    pub interval_us: u32,
}

/// One light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lamp {
    pub id: u16,
    /// Position in micrometers from the device's top left corner.
    pub at: (u32, u32, u32),
    pub programmable: bool,
}

/// Report ids, which a device may choose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Ids {
    attributes: u8,
    response: u8,
    multi: u8,
    range: u8,
    control: u8,
}

pub struct LampArray {
    handle: Handle,
    ids: Ids,
    attributes: Attributes,
}

/// The connected devices that follow the standard.
pub fn devices() -> Vec<Device> {
    hid::devices().into_iter().filter(is_one).collect()
}

pub fn is_one(d: &Device) -> bool {
    d.usage_page == PAGE && d.usage == LAMP_ARRAY
}

impl LampArray {
    /// Opens a device and reads its attributes; changes nothing.
    pub fn open(path: &str) -> crate::Result<Self> {
        let handle = Handle::open(path)?;
        let ids = handle.preparsed(report_ids).flatten().ok_or_else(|| {
            crate::Error::new(
                windows::Win32::Foundation::E_NOTIMPL,
                "not a lighting device of the standard layout",
            )
        })?;
        let mut a = Self {
            handle,
            ids,
            attributes: Attributes::default(),
        };
        let r = a.get(ids.attributes)?;
        a.attributes = parse_attributes(&r[1..]);
        Ok(a)
    }

    pub fn attributes(&self) -> Attributes {
        self.attributes
    }

    /// Reads where the lights are, for at most `max` of them. The device moves on to the next
    /// light by itself after each answer; lights it does not tell about are left out.
    pub fn lamps(&self, max: u16) -> Vec<Lamp> {
        let n = self.attributes.lamps.min(max);
        let mut out: Vec<Lamp> = Vec::new();
        for _ in 0..n {
            let Ok(r) = self.get(self.ids.response) else {
                break;
            };
            let l = parse_lamp(&r[1..]);
            if out.iter().all(|o| o.id != l.id) && l.id < self.attributes.lamps {
                out.push(l);
            }
        }
        out.sort_by_key(|l| l.id);
        out
    }

    /// `true`: the device shows its own effects again. `false`: it shows what we send.
    pub fn set_autonomous(&self, on: bool) -> crate::Result<()> {
        self.set(&control_report(self.ids.control, on))
    }

    /// All lights in one color.
    pub fn set_all(&self, c: Rgb) -> crate::Result<()> {
        let last = self.attributes.lamps.saturating_sub(1);
        self.set(&range_report(self.ids.range, 0, last, c))
    }

    /// The lights' colors, from the first one on.
    pub fn set_colors(&self, colors: &[Rgb]) -> crate::Result<()> {
        let n = colors.len().min(self.attributes.lamps as usize);
        for r in multi_reports(self.ids.multi, &colors[..n]) {
            self.set(&r)?;
        }
        Ok(())
    }

    fn get(&self, id: u8) -> crate::Result<[u8; FEATURE_LEN]> {
        let mut buf = [0u8; FEATURE_LEN];
        buf[0] = id;
        // SAFETY: a live handle; the buffer is as long as the device's feature reports, which
        // `report_ids` checked.
        let ok = unsafe {
            HidD_GetFeature(
                self.handle.raw(),
                buf.as_mut_ptr().cast(),
                FEATURE_LEN as u32,
            )
        };
        if ok == 0 {
            return Err(crate::Error::from_thread());
        }
        Ok(buf)
    }

    fn set(&self, report: &[u8; FEATURE_LEN]) -> crate::Result<()> {
        // SAFETY: as in `get`; the report's id is one of the standard's update and control
        // reports of this device.
        let ok = unsafe {
            HidD_SetFeature(
                self.handle.raw(),
                report.as_ptr().cast(),
                FEATURE_LEN as u32,
            )
        };
        if ok == 0 {
            return Err(crate::Error::from_thread());
        }
        Ok(())
    }
}

/// Windows' own Dynamic Lighting, whose settings Windows' Settings keeps here. Not an API
/// Microsoft documents: read to tell the user, and changed only when they ask, as Windows'
/// "Use Dynamic Lighting on my devices" switch does.
const WINDOWS_LIGHTING: &str = r"Software\Microsoft\Lighting";
const WINDOWS_LIGHTING_ON: &str = "AmbientLightingEnabled";
/// How device paths start, which the keys leave out.
const WIN32_DEVICES: &str = r"\\?\";

/// Windows' Dynamic Lighting also sets this device's colors.
pub fn windows_lighting(path: &str) -> bool {
    let on = |sub: &str| {
        crate::sysinfo::reg_dword(HKEY_CURRENT_USER, sub, WINDOWS_LIGHTING_ON)
            .is_none_or(|v| v != 0)
    };
    let device = path.trim_start_matches(WIN32_DEVICES);
    on(WINDOWS_LIGHTING) && on(&format!(r"{WINDOWS_LIGHTING}\Devices\{device}"))
}

/// Turns Windows' Dynamic Lighting on or off for all devices (this user).
pub fn set_windows_lighting(on: bool) -> crate::Result<()> {
    let sub = crate::wide(WINDOWS_LIGHTING);
    let name = crate::wide(WINDOWS_LIGHTING_ON);
    let v = on as u32;
    // SAFETY: NUL-terminated key and value names; the data is one DWORD.
    let r = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_DWORD.0,
            Some((&raw const v).cast()),
            4,
        )
    };
    r.ok()
}

/// The report ids of a device that has the standard's reports in the standard's layout.
fn report_ids(data: PHIDP_PREPARSED_DATA) -> Option<Ids> {
    let mut caps = HIDP_CAPS::default();
    // SAFETY: live preparsed data and a local out-pointer.
    if unsafe { HidP_GetCaps(data, &mut caps) } != HIDP_STATUS_SUCCESS {
        return None;
    }
    if (caps.UsagePage, caps.Usage) != (PAGE, LAMP_ARRAY)
        || caps.FeatureReportByteLength as usize != FEATURE_LEN
    {
        return None;
    }
    let mut n = caps.NumberFeatureValueCaps;
    let mut values = vec![HIDP_VALUE_CAPS::default(); n as usize];
    // SAFETY: `values` holds `n` elements; live preparsed data.
    let r = unsafe { HidP_GetValueCaps(HidP_Feature, values.as_mut_ptr(), &mut n, data) };
    if r != HIDP_STATUS_SUCCESS {
        return None;
    }
    values.truncate(n as usize);
    let id_of = |report: u16, bits: u32| {
        let of: Vec<_> = values
            .iter()
            .filter(|v| v.LinkUsagePage == PAGE && v.LinkUsage == report)
            .collect();
        let id = of.first()?.ReportID;
        let total: u32 = of.iter().map(|v| value_bits(v)).sum();
        (of.iter().all(|v| v.ReportID == id) && total == bits).then_some(id)
    };
    Some(Ids {
        attributes: id_of(ATTRIBUTES, 22 * 8)?,
        response: id_of(LAMP_RESPONSE, 28 * 8)?,
        multi: id_of(MULTI_UPDATE, 50 * 8)?,
        range: id_of(RANGE_UPDATE, 9 * 8)?,
        control: id_of(CONTROL, 8)?,
    })
}

/// How many bits of the report a value takes.
fn value_bits(v: &HIDP_VALUE_CAPS) -> u32 {
    let n = if v.IsRange != 0 {
        // SAFETY: IsRange says which of the two layouts (both plain integers) is filled.
        let r = unsafe { v.Anonymous.Range };
        u32::from(r.DataIndexMax - r.DataIndexMin) + 1
    } else {
        u32::from(v.ReportCount)
    };
    n * u32::from(v.BitSize)
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// `b` is the report without its id.
fn parse_attributes(b: &[u8]) -> Attributes {
    Attributes {
        lamps: u16_at(b, 0),
        size: (u32_at(b, 2), u32_at(b, 6), u32_at(b, 10)),
        kind: u32_at(b, 14),
        interval_us: u32_at(b, 18),
    }
}

fn parse_lamp(b: &[u8]) -> Lamp {
    Lamp {
        id: u16_at(b, 0),
        at: (u32_at(b, 2), u32_at(b, 6), u32_at(b, 10)),
        programmable: b[26] != 0,
    }
}

fn control_report(id: u8, autonomous: bool) -> [u8; FEATURE_LEN] {
    let mut r = [0u8; FEATURE_LEN];
    r[0] = id;
    r[1] = autonomous as u8;
    r
}

fn range_report(id: u8, first: u16, last: u16, c: Rgb) -> [u8; FEATURE_LEN] {
    let mut r = [0u8; FEATURE_LEN];
    r[0] = id;
    r[1] = COMPLETE;
    r[2..4].copy_from_slice(&first.to_le_bytes());
    r[4..6].copy_from_slice(&last.to_le_bytes());
    r[6..10].copy_from_slice(&[c.0, c.1, c.2, 255]);
    r
}

/// The multi updates that set the lights from 0 on; the last one completes the update.
fn multi_reports(id: u8, colors: &[Rgb]) -> Vec<[u8; FEATURE_LEN]> {
    let batches = colors.len().div_ceil(BATCH);
    colors
        .chunks(BATCH)
        .enumerate()
        .map(|(i, chunk)| {
            let mut r = [0u8; FEATURE_LEN];
            r[0] = id;
            r[1] = chunk.len() as u8;
            r[2] = if i + 1 == batches { COMPLETE } else { 0 };
            for (k, c) in chunk.iter().enumerate() {
                let lamp = (i * BATCH + k) as u16;
                r[3 + k * 2..5 + k * 2].copy_from_slice(&lamp.to_le_bytes());
                let at = 3 + BATCH * 2 + k * 4;
                r[at..at + 4].copy_from_slice(&[c.0, c.1, c.2, 255]);
            }
            r
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_device_report() {
        let r = range_report(5, 0, 299, (1, 2, 3));
        assert_eq!(&r[..10], &[5, 1, 0, 0, 43, 1, 1, 2, 3, 255]);
        assert!(r[10..].iter().all(|&b| b == 0));
    }

    #[test]
    fn single_light_reports() {
        let colors: Vec<Rgb> = (0..10).map(|i| (i, 100 + i, 200)).collect();
        let r = multi_reports(4, &colors);
        assert_eq!(r.len(), 2);
        // Eight lights, more to come.
        assert_eq!(&r[0][..3], &[4, 8, 0]);
        assert_eq!(&r[0][3..7], &[0, 0, 1, 0]);
        assert_eq!(&r[0][19..27], &[0, 100, 200, 255, 1, 101, 200, 255]);
        // The last two; the update is complete.
        assert_eq!(&r[1][..7], &[4, 2, 1, 8, 0, 9, 0]);
        assert_eq!(&r[1][19..23], &[8, 108, 200, 255]);
        assert!(multi_reports(4, &[]).is_empty());
    }

    #[test]
    fn control() {
        assert_eq!(&control_report(6, false)[..3], &[6, 0, 0]);
        assert_eq!(&control_report(6, true)[..3], &[6, 1, 0]);
    }

    #[test]
    fn reads_reports() {
        let mut b = vec![0u8; 28];
        b[0..2].copy_from_slice(&8u16.to_le_bytes());
        b[2..6].copy_from_slice(&300_000u32.to_le_bytes());
        b[14..18].copy_from_slice(&7u32.to_le_bytes());
        b[18..22].copy_from_slice(&33_000u32.to_le_bytes());
        let a = parse_attributes(&b);
        assert_eq!((a.lamps, a.size.0), (8, 300_000));
        assert_eq!((a.kind, a.interval_us), (7, 33_000));
        b[26] = 1;
        assert!(parse_lamp(&b).programmable);
    }
}
