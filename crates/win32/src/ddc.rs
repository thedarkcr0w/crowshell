//! A display's own settings, the ones its buttons change: brightness, contrast, its loudspeaker
//! and which plug it shows. Monitors are asked over the cable (DDC/CI); not all answer, some
//! only when that is turned on in their own menu. A laptop's panel has a brightness of its own.
//! Every question takes a monitor some tens of milliseconds: worker threads only.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/monitor/using-the-low-level-monitor-configuration-functions>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/physicalmonitorenumerationapi/nf-physicalmonitorenumerationapi-getphysicalmonitorsfromhmonitor>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lowlevelmonitorconfigurationapi/nf-lowlevelmonitorconfigurationapi-getvcpfeatureandvcpfeaturereply>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/lowlevelmonitorconfigurationapi/nf-lowlevelmonitorconfigurationapi-capabilitiesrequestandcapabilitiesreply>
//! - <https://learn.microsoft.com/en-us/windows/win32/power/ioctl-video-query-display-brightness>
//! - VESA MCCS 2.2a, for what the codes are

use core::time::Duration;

use windows::Win32::Devices::Display::{
    CapabilitiesRequestAndCapabilitiesReply, DestroyPhysicalMonitors, GetCapabilitiesStringLength,
    GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    GetVCPFeatureAndVCPFeatureReply, IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
    IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS, IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS, PHYSICAL_MONITOR,
    SetVCPFeature,
};
use windows::Win32::Foundation::{E_FAIL, HANDLE};

use crate::hw::dev::{Device, GENERIC_READ, GENERIC_WRITE};

/// Something a display can be set to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Knob {
    Brightness,
    Contrast,
    /// Of the loudspeaker in it.
    Volume,
    /// The plug it shows.
    Input,
    /// 1 on, 4 and 5 off.
    Power,
}

impl Knob {
    /// Its VCP code.
    fn code(self) -> u8 {
        match self {
            Knob::Brightness => 0x10,
            Knob::Contrast => 0x12,
            Knob::Volume => 0x62,
            Knob::Input => 0x60,
            Knob::Power => 0xD6,
        }
    }
}

/// A display that answers.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Screen {
    /// `\\.\DISPLAY1`.
    pub device: String,
    /// Now and the most.
    pub brightness: Option<(u32, u32)>,
    pub contrast: Option<(u32, u32)>,
    pub volume: Option<(u32, u32)>,
    /// The plug it shows, and all it has.
    pub input: Option<u8>,
    pub inputs: Vec<u8>,
    /// It can be turned off.
    pub power: bool,
    /// A laptop's own panel.
    pub built_in: bool,
}

/// What a display's plug is called.
pub fn input_name(code: u8) -> String {
    match code {
        0x01 | 0x02 => format!("VGA {code}"),
        0x03 | 0x04 => format!("DVI {}", code - 2),
        0x0F => "DisplayPort 1".into(),
        0x10 => "DisplayPort 2".into(),
        0x11 => "HDMI 1".into(),
        0x12 => "HDMI 2".into(),
        0x1A | 0x1B => format!("USB-C {}", code - 0x19),
        n => format!("Input {n}"),
    }
}

/// The physical monitors behind a display, let go of on drop.
struct Monitors(Vec<PHYSICAL_MONITOR>);

impl Drop for Monitors {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            // SAFETY: the handles made in `of`, let go of once.
            let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
        }
    }
}

impl Monitors {
    fn of(device: &str) -> Option<Self> {
        let all = crate::monitor::by_device();
        let h = all.into_iter().find(|(_, d)| d == device)?.0;
        let mut n = 0;
        // SAFETY: a live monitor; the array is as long as it said.
        unsafe {
            GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut n).ok()?;
            let mut v = vec![PHYSICAL_MONITOR::default(); n as usize];
            GetPhysicalMonitorsFromHMONITOR(h, &mut v).ok()?;
            (n > 0).then_some(Self(v))
        }
    }

    fn handle(&self) -> HANDLE {
        self.0[0].hPhysicalMonitor
    }

    /// Now and the most; monitors miss a question now and then.
    fn get(&self, k: Knob) -> Option<(u32, u32)> {
        for again in [true, true, false] {
            let (mut now, mut most) = (0, 0);
            // SAFETY: a live handle; out-pointers are locals.
            let ok = unsafe {
                GetVCPFeatureAndVCPFeatureReply(
                    self.handle(),
                    k.code(),
                    None,
                    &mut now,
                    Some(&mut most),
                )
            };
            if ok != 0 {
                return Some((now, most));
            }
            if again {
                std::thread::sleep(Duration::from_millis(60));
            }
        }
        None
    }

    fn set(&self, k: Knob, value: u32) -> crate::Result<()> {
        for again in [true, true, false] {
            // SAFETY: a live handle.
            if unsafe { SetVCPFeature(self.handle(), k.code(), value) } != 0 {
                return Ok(());
            }
            if again {
                std::thread::sleep(Duration::from_millis(60));
            }
        }
        Err(E_FAIL.into())
    }

    /// What it says it can do: "(prot(monitor)vcp(10 12 60(11 12 0F))...)".
    fn capabilities(&self) -> Option<String> {
        let mut n = 0;
        // SAFETY: a live handle; the buffer is as long as it said.
        unsafe {
            if GetCapabilitiesStringLength(self.handle(), &mut n) == 0 || n == 0 {
                return None;
            }
            let mut b = vec![0u8; n as usize];
            if CapabilitiesRequestAndCapabilitiesReply(self.handle(), &mut b) == 0 {
                return None;
            }
            Some(String::from_utf8_lossy(&b).trim_end_matches('\0').into())
        }
    }
}

/// The values a display's capabilities list for a code: `60(11 12 0F)`.
fn values(capabilities: &str, code: u8) -> Vec<u8> {
    let Some(at) = capabilities.find("vcp(") else {
        return Vec::new();
    };
    let mut rest = &capabilities[at + 4..];
    // Codes, each perhaps with values in brackets.
    while let Some(c) = rest.chars().next() {
        match c {
            ')' => break,
            c if c.is_ascii_hexdigit() => {
                // Two digits each; some write them without spaces between.
                let n = rest
                    .chars()
                    .take_while(char::is_ascii_hexdigit)
                    .count()
                    .min(2);
                let this = u8::from_str_radix(&rest[..n], 16).ok();
                rest = rest[n..].trim_start();
                if let Some(inner) = rest.strip_prefix('(') {
                    let end = inner.find(')').unwrap_or(inner.len());
                    if this == Some(code) {
                        let digits: Vec<char> = inner[..end]
                            .chars()
                            .filter(char::is_ascii_hexdigit)
                            .collect();
                        let two = |c: &[char]| c.iter().collect::<String>();
                        return digits
                            .chunks(2)
                            .filter_map(|c| u8::from_str_radix(&two(c), 16).ok())
                            .collect();
                    }
                    rest = inner.get(end + 1..).unwrap_or_default();
                }
            }
            c => rest = &rest[c.len_utf8()..],
        }
    }
    Vec::new()
}

/// Asks a display for all it can be set to; `None` when it doesn't answer.
pub fn read(device: &str) -> Option<Screen> {
    let m = Monitors::of(device)?;
    let range = |k| m.get(k).filter(|(now, most)| *most > 0 && now <= most);
    let brightness = range(Knob::Brightness);
    let contrast = range(Knob::Contrast);
    if brightness.is_none() && contrast.is_none() {
        return None;
    }
    let says = m.capabilities().unwrap_or_default();
    let mut inputs = values(&says, Knob::Input.code());
    inputs.dedup();
    // Some give the plug in the low byte only.
    let input = m.get(Knob::Input).map(|(now, _)| now as u8);
    if !input.is_some_and(|i| inputs.contains(&i)) || inputs.len() > 8 {
        inputs.clear();
    }
    Some(Screen {
        device: device.into(),
        brightness,
        contrast,
        volume: range(Knob::Volume),
        input,
        inputs,
        power: !values(&says, Knob::Power.code()).is_empty(),
        built_in: false,
    })
}

/// Only its brightness, in percent.
pub fn brightness(device: &str) -> Option<u32> {
    let m = Monitors::of(device)?;
    let (now, most) = m.get(Knob::Brightness)?;
    (most > 0).then(|| (now * 100).div_ceil(most).min(100))
}

pub fn set(device: &str, k: Knob, value: u32) -> crate::Result<()> {
    Monitors::of(device)
        .ok_or_else(crate::Error::empty)?
        .set(k, value)
}

/// Sets the brightness in percent.
pub fn set_brightness(device: &str, percent: u32) -> crate::Result<()> {
    let m = Monitors::of(device).ok_or_else(crate::Error::empty)?;
    let (_, most) = m.get(Knob::Brightness).ok_or_else(crate::Error::empty)?;
    m.set(Knob::Brightness, percent.min(100) * most / 100)
}

// --- A laptop's panel -------------------------------------------------------------------------

/// The brightness of a laptop's own panel in percent, and the steps it has.
pub fn panel() -> Option<(u32, Vec<u8>)> {
    let d = Device::open(r"\\.\LCD", GENERIC_READ).ok()?;
    let mut steps = [0u8; 256];
    let n = d
        .ask(IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS, &[], &mut steps)
        .ok()?;
    // DISPLAY_BRIGHTNESS: which of the two is used (1 plugged in, 2 on battery, 3 both), both.
    let mut b = [0u8; 3];
    let got = d
        .ask(IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, &[], &mut b)
        .ok()?;
    if got < 3 || n == 0 {
        return None;
    }
    let battery = crate::power::status().on_ac == Some(false);
    let now = if battery { b[2] } else { b[1] };
    Some((u32::from(now), steps[..n].to_vec()))
}

pub fn set_panel(percent: u32) -> crate::Result<()> {
    let (_, steps) = panel().ok_or_else(crate::Error::empty)?;
    let near = steps
        .into_iter()
        .min_by_key(|s| u32::from(*s).abs_diff(percent))
        .ok_or_else(crate::Error::empty)?;
    let d = Device::open(r"\\.\LCD", GENERIC_READ | GENERIC_WRITE)?;
    d.ask(
        IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
        &[3, near, near],
        &mut [],
    )
    .map(|_| ())
}

/// The main display, and whether it is a laptop's own panel.
fn main() -> Option<(String, bool)> {
    let device = crate::monitor::primary_device()?;
    let about = crate::display::about();
    let built_in = about.iter().any(|a| a.device == device && a.built_in);
    Some((device, built_in))
}

/// The brightness of the main display, in percent; `None` when it doesn't answer.
pub fn main_brightness() -> Option<u32> {
    match main()? {
        (_, true) => Some(panel()?.0),
        (device, false) => brightness(&device),
    }
}

pub fn set_main_brightness(percent: u32) -> crate::Result<()> {
    match main().ok_or_else(crate::Error::empty)? {
        (_, true) => set_panel(percent),
        (device, false) => set_brightness(&device, percent),
    }
}

/// What a display can be set to, be it a monitor or a laptop's panel.
pub fn any(device: &str, built_in: bool) -> Option<Screen> {
    if !built_in {
        return read(device);
    }
    let (now, _) = panel()?;
    Some(Screen {
        device: device.into(),
        brightness: Some((now, 100)),
        built_in: true,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_capabilities() {
        let s = "(prot(monitor)type(LCD)model(X)cmds(01 02 03)vcp(02 04 10 12 14(05 08 0B) \
                 60(11 12 0F ) 62 D6(01 04 05)DC(00 60))mccs_ver(2.2))";
        assert_eq!(values(s, 0x60), [0x11, 0x12, 0x0F]);
        assert_eq!(values(s, 0x14), [5, 8, 0x0B]);
        assert_eq!(values(s, 0xD6), [1, 4, 5]);
        assert!(values(s, 0x10).is_empty() && values(s, 0x99).is_empty());
        let close = "vcp(02 10 12 14(05 06)60(11120F)FF)mswhql(1)";
        assert_eq!(values(close, 0x60), [0x11, 0x12, 0x0F]);
        assert!(values("", 0x60).is_empty() && values("vcp(60(", 0x60).is_empty());
        assert_eq!(input_name(0x12), "HDMI 2");
        assert_eq!(input_name(0x0F), "DisplayPort 1");
    }

    /// Only reads (machine dependent).
    #[test]
    #[ignore]
    fn asks_the_displays() {
        for d in crate::display::device_names() {
            let t = std::time::Instant::now();
            let says = Monitors::of(&d).and_then(|m| m.capabilities());
            println!("{d}: {:?} in {:?}; {says:?}", read(&d), t.elapsed());
        }
        println!("panel {:?}", panel());
    }
}
