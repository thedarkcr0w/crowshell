//! Game controllers: which are connected and what is pressed on them. Xbox controllers (and
//! those that say they are one) by XInput, everything else by the multimedia joystick
//! functions. Nothing here keeps the controller to itself: games go on reading it.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/xinput/nf-xinput-xinputgetstate>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/xinput/nf-xinput-xinputgetbatteryinformation>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/joystickapi/nf-joystickapi-joygetposex>
//! - <https://learn.microsoft.com/en-us/windows/win32/xinput/xinput-and-directinput>

use windows::Win32::Media::Multimedia::{
    JOYCAPS_HASPOV, JOYCAPS_HASR, JOYCAPS_HASU, JOYCAPS_HASV, JOYCAPS_HASZ, JOYCAPSW, JOYINFOEX,
    joyGetDevCapsW, joyGetPosEx,
};
use windows::Win32::UI::Input::XboxController::{
    BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL, BATTERY_TYPE_DISCONNECTED, BATTERY_TYPE_UNKNOWN,
    BATTERY_TYPE_WIRED, XINPUT_BATTERY_INFORMATION, XINPUT_CAPABILITIES, XINPUT_FLAG, XINPUT_STATE,
    XINPUT_VIBRATION, XInputGetBatteryInformation, XInputGetCapabilities, XInputGetState,
    XInputSetState,
};

use crate::hid;

/// `JOY_RETURNALL`: axes, hat and buttons.
const JOY_RETURNALL: u32 = 0xFF;

/// Which controller: Windows' number for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    /// 0 to 3.
    Xbox(u32),
    /// 0 to 15.
    Other(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Battery {
    /// It has none, or Windows doesn't say.
    Unknown,
    Wired,
    /// 0 (empty) to 3 (full).
    Level(u8),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pad {
    pub id: Id,
    pub name: String,
    pub battery: Battery,
    /// How many buttons and axes it has (of one that is not an Xbox controller).
    pub buttons: u32,
    pub axes: u32,
    pub hat: bool,
}

/// The buttons of an Xbox controller, in [`Reading::Xbox`].
pub mod button {
    pub const UP: u16 = 0x1;
    pub const DOWN: u16 = 0x2;
    pub const LEFT: u16 = 0x4;
    pub const RIGHT: u16 = 0x8;
    pub const START: u16 = 0x10;
    pub const BACK: u16 = 0x20;
    pub const LEFT_STICK: u16 = 0x40;
    pub const RIGHT_STICK: u16 = 0x80;
    pub const LEFT_SHOULDER: u16 = 0x100;
    pub const RIGHT_SHOULDER: u16 = 0x200;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

/// What is pressed. Sticks go from -1 to 1 (right and up), triggers and axes from 0 to 1.
#[derive(Clone, PartialEq, Debug)]
pub enum Reading {
    Xbox {
        buttons: u16,
        triggers: (f32, f32),
        left: (f32, f32),
        right: (f32, f32),
    },
    Other {
        /// Bit by bit.
        buttons: u32,
        axes: Vec<f32>,
        /// Degrees clockwise from up, while it is pushed.
        hat: Option<f32>,
    },
}

/// What an axis of a joystick can say, for [`read`].
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Range {
    least: u32,
    most: u32,
}

impl Range {
    fn part(self, v: u32) -> f32 {
        let all = self.most.saturating_sub(self.least).max(1);
        (v.saturating_sub(self.least) as f32 / all as f32).clamp(0.0, 1.0)
    }
}

fn caps(n: u32) -> Option<JOYCAPSW> {
    let mut c = JOYCAPSW::default();
    // SAFETY: the structure and its size.
    let r = unsafe { joyGetDevCapsW(n as usize, &mut c, size_of::<JOYCAPSW>() as u32) };
    (r == 0).then_some(c)
}

/// The axes a joystick has, in the order of [`JOYINFOEX`].
fn ranges(c: &JOYCAPSW) -> [Option<Range>; 6] {
    let has = |bit: u32| c.wCaps & bit != 0;
    let some = |on: bool, least, most| on.then_some(Range { least, most });
    [
        some(true, c.wXmin, c.wXmax),
        some(true, c.wYmin, c.wYmax),
        some(has(JOYCAPS_HASZ), c.wZmin, c.wZmax),
        some(has(JOYCAPS_HASR), c.wRmin, c.wRmax),
        some(has(JOYCAPS_HASU), c.wUmin, c.wUmax),
        some(has(JOYCAPS_HASV), c.wVmin, c.wVmax),
    ]
}

/// The controllers that are connected. Asking for ones that are not takes its time: worker
/// threads only, and not often.
pub fn connected() -> Vec<Pad> {
    let devices = hid::devices();
    // HID devices that are Xbox controllers too say so in their path.
    let is_xbox = |d: &&hid::Device| d.path.to_ascii_lowercase().contains("ig_");
    let xbox: Vec<&hid::Device> = devices.iter().filter(is_xbox).collect();
    let mut out: Vec<Pad> = (0..4)
        .filter(|n| read_xbox(*n).is_some())
        .map(|n| Pad {
            id: Id::Xbox(n),
            name: xbox_name(n, &xbox),
            battery: battery(n),
            buttons: 14,
            axes: 6,
            hat: true,
        })
        .collect();
    for n in 0..16 {
        let Some(c) = caps(n) else { continue };
        let ids = (c.wMid, c.wPid);
        if xbox.iter().any(|d| (d.vendor, d.product) == ids) || info(n).is_none() {
            continue;
        }
        let device = devices
            .iter()
            .find(|d| (d.vendor, d.product) == ids && !d.name.is_empty());
        out.push(Pad {
            id: Id::Other(n),
            name: device.map_or_else(|| "Game controller".into(), |d| d.name.clone()),
            battery: Battery::Unknown,
            buttons: c.wNumButtons.min(32),
            axes: ranges(&c).iter().flatten().count() as u32,
            hat: c.wCaps & JOYCAPS_HASPOV != 0,
        });
    }
    out
}

fn xbox_name(n: u32, devices: &[&hid::Device]) -> String {
    let mut c = XINPUT_CAPABILITIES::default();
    // SAFETY: a local out-pointer.
    let _ = unsafe { XInputGetCapabilities(n, XINPUT_FLAG(0), &mut c) };
    let kind = match c.SubType.0 {
        2 => "Steering wheel",
        3 | 19 => "Arcade stick",
        4 => "Flight stick",
        5 => "Dance pad",
        6 | 7 | 11 => "Guitar",
        8 => "Drums",
        _ => "Xbox controller",
    };
    // With one there is no doubt whose name it is.
    match devices {
        [one] if kind == "Xbox controller" && !one.name.is_empty() => one.name.clone(),
        _ => kind.into(),
    }
}

fn battery(n: u32) -> Battery {
    let mut b = XINPUT_BATTERY_INFORMATION::default();
    // SAFETY: a local out-pointer.
    let r = unsafe { XInputGetBatteryInformation(n, BATTERY_DEVTYPE_GAMEPAD, &mut b) };
    let BATTERY_LEVEL(level) = b.BatteryLevel;
    match b.BatteryType {
        _ if r != 0 => Battery::Unknown,
        BATTERY_TYPE_WIRED => Battery::Wired,
        BATTERY_TYPE_DISCONNECTED | BATTERY_TYPE_UNKNOWN => Battery::Unknown,
        _ => Battery::Level(level),
    }
}

fn stick(x: i16, y: i16) -> (f32, f32) {
    let one = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
    (one(x), one(y))
}

fn read_xbox(n: u32) -> Option<Reading> {
    let mut s = XINPUT_STATE::default();
    // SAFETY: a local out-pointer.
    if unsafe { XInputGetState(n, &mut s) } != 0 {
        return None;
    }
    let g = s.Gamepad;
    Some(Reading::Xbox {
        buttons: g.wButtons.0,
        triggers: (
            f32::from(g.bLeftTrigger) / 255.0,
            f32::from(g.bRightTrigger) / 255.0,
        ),
        left: stick(g.sThumbLX, g.sThumbLY),
        right: stick(g.sThumbRX, g.sThumbRY),
    })
}

fn info(n: u32) -> Option<JOYINFOEX> {
    let mut i = JOYINFOEX {
        dwSize: size_of::<JOYINFOEX>() as u32,
        dwFlags: JOY_RETURNALL,
        ..Default::default()
    };
    // SAFETY: the structure with its size and what is asked for.
    (unsafe { joyGetPosEx(n, &mut i) } == 0).then_some(i)
}

fn read_other(n: u32) -> Option<Reading> {
    let i = info(n)?;
    let values = [i.dwXpos, i.dwYpos, i.dwZpos, i.dwRpos, i.dwUpos, i.dwVpos];
    let c = caps(n)?;
    let axes = ranges(&c).into_iter().zip(values);
    let pov = i.dwPOV;
    Some(Reading::Other {
        buttons: i.dwButtons,
        axes: axes.filter_map(|(r, v)| Some(r?.part(v))).collect(),
        hat: (c.wCaps & JOYCAPS_HASPOV != 0 && pov < 36000).then_some(pov as f32 / 100.0),
    })
}

/// What is pressed now; nothing when it went away.
pub fn read(id: Id) -> Option<Reading> {
    match id {
        Id::Xbox(n) => read_xbox(n),
        Id::Other(n) => read_other(n),
    }
}

/// Shakes an Xbox controller: the heavy motor and the light one, 0 to 1. It goes on until it
/// is set to 0.
pub fn vibrate(id: Id, heavy: f32, light: f32) -> bool {
    let Id::Xbox(n) = id else { return false };
    let speed = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u16;
    let v = XINPUT_VIBRATION {
        wLeftMotorSpeed: speed(heavy),
        wRightMotorSpeed: speed(light),
    };
    // SAFETY: the structure outlives the call.
    unsafe { XInputSetState(n, &v) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_are_parts_of_their_range() {
        let r = Range {
            least: 100,
            most: 300,
        };
        assert_eq!(r.part(50), 0.0);
        assert_eq!(r.part(200), 0.5);
        assert_eq!(r.part(999), 1.0);
        assert_eq!(Range::default().part(0), 0.0);
        assert_eq!(stick(i16::MIN, i16::MAX), (-1.0, 1.0));
    }

    #[test]
    #[ignore = "reads this machine's controllers"]
    fn lists_controllers() {
        for p in connected() {
            println!("{p:?} {:?}", read(p.id));
        }
    }
}
