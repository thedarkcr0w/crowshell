//! OpenRGB's SDK server, which the user turns on in OpenRGB. Written from the protocol's
//! documentation (OpenRGB itself is under the GPL; none of its code is here):
//! <https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/master/Documentation/OpenRGBSDK.md>
//!
//! Effects a device stores when they are chosen (the modes marked "automatic save") are never
//! chosen: nothing is written to a device's flash.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::rc::Rc;

use super::{Lights, Result};
use crate::effect::{Effect, Look};
use crate::{Info, Kind, Rgb, http, slug};

pub const PORT: u16 = 6742;
const MAGIC: &[u8; 4] = b"ORGB";
/// The newest version of the protocol spoken here.
const VERSION: u32 = 4;
/// Longest answer read.
const LIMIT: usize = 4 << 20;

const CONTROLLER_COUNT: u32 = 0;
const CONTROLLER_DATA: u32 = 1;
const PROTOCOL_VERSION: u32 = 40;
const CLIENT_NAME: u32 = 50;
const DEVICES_CHANGED: u32 = 100;
const UPDATE_LEDS: u32 = 1050;
const CUSTOM_MODE: u32 = 1100;
const UPDATE_MODE: u32 = 1101;

/// Mode flags.
const HAS_SPEED: u32 = 1 << 0;
const HAS_BRIGHTNESS: u32 = 1 << 4;
const HAS_OWN_COLORS: u32 = 1 << 6;
const HAS_RANDOM: u32 = 1 << 7;
const AUTOMATIC_SAVE: u32 = 1 << 9;
/// Color modes.
const OWN_COLORS: u32 = 2;
const RANDOM: u32 = 3;

struct Server {
    stream: TcpStream,
    version: u32,
    /// Its devices changed since they were read.
    stale: bool,
}

fn header(device: u32, id: u32, len: usize) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[..4].copy_from_slice(MAGIC);
    h[4..8].copy_from_slice(&device.to_le_bytes());
    h[8..12].copy_from_slice(&id.to_le_bytes());
    h[12..].copy_from_slice(&(len as u32).to_le_bytes());
    h
}

impl Server {
    fn connect() -> Result<Self> {
        let stream = http::connect(PORT).map_err(|e| e.to_string())?;
        let mut s = Self {
            stream,
            version: 0,
            stale: false,
        };
        // A server of the first version doesn't answer this; the read times out then.
        s.send(0, PROTOCOL_VERSION, &VERSION.to_le_bytes())?;
        if let Ok(b) = s.answer(PROTOCOL_VERSION) {
            s.version = Reader(&b).u32().unwrap_or(0).min(VERSION);
        }
        s.send(0, CLIENT_NAME, b"CrowShell\0")?;
        Ok(s)
    }

    fn send(&mut self, device: u32, id: u32, body: &[u8]) -> Result<()> {
        let mut b = header(device, id, body.len()).to_vec();
        b.extend_from_slice(body);
        self.stream.write_all(&b).map_err(|e| e.to_string())
    }

    /// Whether the server said by itself that its devices changed. Waits for nothing.
    fn devices_changed(&mut self) -> bool {
        let mut h = [0u8; 16];
        for _ in 0..16 {
            let there = self.stream.set_nonblocking(true).is_ok()
                && self.stream.peek(&mut h).is_ok_and(|n| n == h.len());
            let _ = self.stream.set_nonblocking(false);
            if !there {
                break;
            }
            let mut r = Reader(&h[8..]);
            let (got, len) = (r.u32().unwrap_or(0), r.u32().unwrap_or(0) as usize);
            if got == DEVICES_CHANGED || &h[..4] != MAGIC || len > LIMIT {
                return true;
            }
            // Something else: past it.
            let mut b = vec![0u8; h.len() + len];
            if self.stream.read_exact(&mut b).is_err() {
                return true;
            }
        }
        false
    }

    /// The answer to `id`; anything else the server says meanwhile is skipped.
    fn answer(&mut self, id: u32) -> Result<Vec<u8>> {
        for _ in 0..16 {
            let mut h = [0u8; 16];
            self.stream.read_exact(&mut h).map_err(|e| e.to_string())?;
            let mut r = Reader(&h[8..]);
            let (got, len) = (r.u32().unwrap_or(0), r.u32().unwrap_or(0) as usize);
            if &h[..4] != MAGIC || len > LIMIT {
                return Err("not OpenRGB".into());
            }
            let mut b = vec![0u8; len];
            self.stream.read_exact(&mut b).map_err(|e| e.to_string())?;
            if got == id {
                return Ok(b);
            }
        }
        Err("OpenRGB doesn't answer".into())
    }
}

/// Reads little-endian numbers and texts; `None` past the end.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn u16(&mut self) -> Option<u16> {
        self.bytes(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn text(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        let t = self.bytes(n)?;
        let end = t.iter().position(|&b| b == 0).unwrap_or(n);
        Some(String::from_utf8_lossy(&t[..end]).into_owned())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Mode {
    name: String,
    value: u32,
    flags: u32,
    speed_min: u32,
    speed_max: u32,
    brightness_min: u32,
    brightness_max: u32,
    colors_min: u32,
    colors_max: u32,
    speed: u32,
    brightness: u32,
    direction: u32,
    color_mode: u32,
    colors: Vec<u32>,
}

impl Mode {
    fn read(r: &mut Reader<'_>, version: u32) -> Option<Self> {
        let v3 = version >= 3;
        let mut m = Mode {
            name: r.text()?,
            value: r.u32()?,
            flags: r.u32()?,
            speed_min: r.u32()?,
            speed_max: r.u32()?,
            ..Mode::default()
        };
        if v3 {
            m.brightness_min = r.u32()?;
            m.brightness_max = r.u32()?;
        }
        m.colors_min = r.u32()?;
        m.colors_max = r.u32()?;
        m.speed = r.u32()?;
        if v3 {
            m.brightness = r.u32()?;
        }
        m.direction = r.u32()?;
        m.color_mode = r.u32()?;
        for _ in 0..r.u16()? {
            m.colors.push(r.u32()?);
        }
        Some(m)
    }

    fn bytes(&self, version: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend((self.name.len() as u16 + 1).to_le_bytes());
        b.extend(self.name.as_bytes());
        b.push(0);
        let mut put = |v: u32| b.extend(v.to_le_bytes());
        put(self.value);
        put(self.flags);
        put(self.speed_min);
        put(self.speed_max);
        if version >= 3 {
            put(self.brightness_min);
            put(self.brightness_max);
        }
        put(self.colors_min);
        put(self.colors_max);
        put(self.speed);
        if version >= 3 {
            put(self.brightness);
        }
        put(self.direction);
        put(self.color_mode);
        b.extend((self.colors.len() as u16).to_le_bytes());
        for c in &self.colors {
            b.extend(c.to_le_bytes());
        }
        b
    }

    /// This mode set up to show `look`, if it can.
    fn with(&self, look: Look) -> Option<Self> {
        if self.flags & AUTOMATIC_SAVE != 0 {
            return None;
        }
        let mut m = self.clone();
        // Between two ends, which some devices have the other way round.
        let between = |a: u32, b: u32, percent: u8| {
            let k = f64::from(percent) / 100.0;
            (f64::from(a) + (f64::from(b) - f64::from(a)) * k).round() as u32
        };
        if look.effect.has_color() {
            if self.flags & HAS_OWN_COLORS == 0 {
                return None;
            }
            m.color_mode = OWN_COLORS;
            let n = self.colors_min.clamp(1, 64) as usize;
            m.colors = vec![color(look.color); n];
        } else if self.flags & HAS_RANDOM != 0 {
            m.color_mode = RANDOM;
        }
        if self.flags & HAS_SPEED != 0 {
            m.speed = between(self.speed_min, self.speed_max, look.speed);
        }
        if self.flags & HAS_BRIGHTNESS != 0 {
            m.brightness = between(self.brightness_min, self.brightness_max, look.brightness);
        } else if look.brightness < 100 {
            return None;
        }
        Some(m)
    }
}

/// Red in the lowest byte.
fn color(c: Rgb) -> u32 {
    u32::from_le_bytes([c.0, c.1, c.2, 0])
}

#[derive(Debug, Default)]
struct Controller {
    kind: u32,
    name: String,
    location: String,
    modes: Vec<Mode>,
    active: usize,
    /// LEDs of each zone.
    zones: Vec<u32>,
    leds: usize,
}

impl Controller {
    /// The answer to CONTROLLER_DATA.
    fn read(b: &[u8], version: u32) -> Option<Self> {
        let mut r = Reader(b);
        let r = &mut r;
        r.u32()?; // size
        let mut c = Controller {
            kind: r.u32()?,
            name: r.text()?,
            ..Controller::default()
        };
        if version >= 1 {
            r.text()?; // vendor
        }
        for _ in 0..3 {
            r.text()?; // description, version, serial
        }
        c.location = r.text()?;
        let modes = r.u16()?;
        c.active = r.u32()? as usize;
        for _ in 0..modes {
            c.modes.push(Mode::read(r, version)?);
        }
        for _ in 0..r.u16()? {
            r.text()?;
            r.u32()?; // type
            r.u32()?;
            r.u32()?;
            c.zones.push(r.u32()?);
            let matrix = r.u16()? as usize;
            r.bytes(matrix)?;
            if version >= 4 {
                for _ in 0..r.u16()? {
                    r.text()?;
                    r.bytes(12)?;
                }
            }
        }
        c.leds = r.u16()? as usize;
        Some(c)
    }

    /// Each zone's LEDs spread from left to right.
    fn positions(&self) -> Vec<f32> {
        let mut p: Vec<f32> = self
            .zones
            .iter()
            .flat_map(|&n| (0..n.min(4096)).map(move |i| i as f32 / n as f32))
            .collect();
        p.resize(self.leds, 0.0);
        p
    }
}

/// OpenRGB's device types.
fn kind(t: u32) -> Kind {
    match t {
        0 => Kind::Motherboard,
        1 => Kind::Memory,
        2 => Kind::Gpu,
        3 => Kind::Cooler,
        4 => Kind::Strip,
        5 => Kind::Keyboard,
        6 => Kind::Mouse,
        7 => Kind::Mousepad,
        8 => Kind::Headset,
        10 => Kind::Controller,
        15 => Kind::Case,
        _ => Kind::Other,
    }
}

thread_local! {
    /// The modes devices were in before they were taken over, by [`key`]: they are found again
    /// each time something is plugged in, showing our colors then.
    static BEFORE: RefCell<HashMap<String, usize>> = RefCell::default();
}

/// Names a device for as long as OpenRGB runs.
fn key(c: &Controller) -> String {
    format!("{}|{}", c.name, c.location)
}

/// The mode to go back to: the one a device was in when it was first taken over, or is in.
fn mode_before(key: &str, now: usize) -> usize {
    BEFORE.with_borrow(|b| b.get(key).copied().unwrap_or(now))
}

struct Device {
    info: Info,
    key: String,
    server: Rc<RefCell<Server>>,
    index: u32,
    modes: Vec<Mode>,
    /// The mode it was in before.
    before: usize,
    /// It shows single colors now.
    direct: bool,
}

/// The devices of a running OpenRGB, without those with the vendor and product ids in
/// `have`, which are controlled without it.
pub fn find(have: &[(u16, u16)]) -> Vec<Box<dyn Lights>> {
    read_all(have).unwrap_or_default()
}

fn read_all(have: &[(u16, u16)]) -> Result<Vec<Box<dyn Lights>>> {
    let mut s = Server::connect()?;
    s.send(0, CONTROLLER_COUNT, &[])?;
    let count = Reader(&s.answer(CONTROLLER_COUNT)?).u32().unwrap_or(0);
    let version = s.version;
    let mut read = Vec::new();
    for i in 0..count.min(64) {
        if version >= 1 {
            s.send(i, CONTROLLER_DATA, &version.to_le_bytes())?;
        } else {
            s.send(i, CONTROLLER_DATA, &[])?;
        }
        let b = s.answer(CONTROLLER_DATA)?;
        read.extend(Controller::read(&b, version).map(|c| (i, c)));
    }
    let server = Rc::new(RefCell::new(s));
    Ok(read
        .into_iter()
        .filter(|(_, c)| {
            let ids = crow_win32::hid::ids_in(&c.location);
            c.leds > 0 && ids.is_none_or(|id| !have.contains(&id))
        })
        .map(|(index, c)| {
            Box::new(Device {
                info: Info {
                    id: format!("openrgb-{}", slug(&c.name)),
                    name: c.name.clone(),
                    kind: kind(c.kind),
                    lights: c.positions(),
                    via: "OpenRGB",
                    note: String::new(),
                    windows_too: false,
                    consent: false,
                },
                before: mode_before(&key(&c), c.active),
                key: key(&c),
                server: server.clone(),
                index,
                modes: c.modes,
                direct: false,
            }) as Box<dyn Lights>
        })
        .collect())
}

/// The mode of a device that shows an effect by itself.
fn mode_for(modes: &[Mode], look: Look) -> Option<(usize, Mode)> {
    let names: &[&str] = match look.effect {
        Effect::Breathing => &["breathing"],
        Effect::Cycle => &["spectrum cycle", "color cycle", "spectrum"],
        Effect::Rainbow => &["rainbow wave", "rainbow"],
        _ => return None,
    };
    names.iter().find_map(|n| {
        let i = modes.iter().position(|m| m.name.eq_ignore_ascii_case(n))?;
        Some((i, modes[i].with(look)?))
    })
}

fn leds_body(colors: &[Rgb]) -> Vec<u8> {
    let mut b = Vec::with_capacity(6 + colors.len() * 4);
    b.extend((6 + colors.len() as u32 * 4).to_le_bytes());
    b.extend((colors.len() as u16).to_le_bytes());
    for c in colors {
        b.extend(color(*c).to_le_bytes());
    }
    b
}

fn mode_body(index: usize, m: &Mode, version: u32) -> Vec<u8> {
    let data = m.bytes(version);
    let mut b = Vec::new();
    b.extend((8 + data.len() as u32).to_le_bytes());
    b.extend((index as u32).to_le_bytes());
    b.extend(data);
    b
}

impl Device {
    fn send(&self, id: u32, body: &[u8]) -> Result<()> {
        let mut s = self.server.borrow_mut();
        // The numbers of the devices may mean others now.
        if s.stale || s.devices_changed() {
            // (A test says nothing to the worker of whoever runs it.)
            if !std::mem::replace(&mut s.stale, true) && cfg!(not(test)) {
                crate::worker::rescan();
            }
            return Err("OpenRGB's devices changed".into());
        }
        s.send(self.index, id, body)
    }

    /// It is ours from now on.
    fn take(&self) {
        BEFORE.with_borrow_mut(|b| _ = b.entry(self.key.clone()).or_insert(self.before));
    }

    fn send_mode(&self, index: usize, m: &Mode) -> Result<()> {
        let version = self.server.borrow().version;
        self.send(UPDATE_MODE, &mode_body(index, m, version))
    }
}

impl Lights for Device {
    fn info(&self) -> &Info {
        &self.info
    }

    fn info_mut(&mut self) -> &mut Info {
        &mut self.info
    }

    fn run(&mut self, look: Look) -> Result<bool> {
        let Some((i, m)) = mode_for(&self.modes, look) else {
            return Ok(false);
        };
        self.direct = false;
        self.take();
        self.send_mode(i, &m)?;
        Ok(true)
    }

    fn show(&mut self, colors: &[Rgb]) -> Result<()> {
        if !self.direct {
            self.take();
            self.send(CUSTOM_MODE, &[])?;
            self.direct = true;
        }
        self.send(UPDATE_LEDS, &leds_body(colors))
    }

    fn release(&mut self) -> Result<()> {
        self.direct = false;
        if let Some(m) = self.modes.get(self.before)
            && m.flags & AUTOMATIC_SAVE == 0
        {
            self.send_mode(self.before, m)?;
        }
        BEFORE.with_borrow_mut(|b| _ = b.remove(&self.key));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(name: &str, flags: u32) -> Mode {
        Mode {
            name: name.into(),
            value: 3,
            flags,
            speed_min: 10,
            speed_max: 0,
            brightness_min: 0,
            brightness_max: 4,
            colors_min: 1,
            colors_max: 2,
            ..Mode::default()
        }
    }

    #[test]
    fn headers() {
        let h = header(2, UPDATE_LEDS, 14);
        assert_eq!(&h[..4], b"ORGB");
        assert_eq!(&h[4..], &[2, 0, 0, 0, 0x1A, 4, 0, 0, 14, 0, 0, 0]);
    }

    #[test]
    fn led_colors() {
        let b = leds_body(&[Rgb(1, 2, 3), Rgb(4, 5, 6)]);
        assert_eq!(b, [14, 0, 0, 0, 2, 0, 1, 2, 3, 0, 4, 5, 6, 0]);
    }

    #[test]
    fn modes_round_trip() {
        let m = Mode {
            colors: vec![color(Rgb(9, 8, 7))],
            ..mode("Breathing", 1)
        };
        for v in [0, 3, 4] {
            let b = m.bytes(v);
            let mut r = Reader(&b);
            let got = Mode::read(&mut r, v).unwrap();
            assert!(r.0.is_empty());
            assert_eq!((got.name, got.colors), (m.name.clone(), m.colors.clone()));
            let body = mode_body(5, &m, v);
            assert_eq!(
                body.len() as u32,
                u32::from_le_bytes(body[..4].try_into().unwrap())
            );
        }
    }

    /// A device as the documentation lays it out.
    fn controller(version: u32) -> Vec<u8> {
        let text = |b: &mut Vec<u8>, t: &str| {
            b.extend((t.len() as u16 + 1).to_le_bytes());
            b.extend(t.as_bytes());
            b.push(0);
        };
        let mut b = vec![0u8; 4];
        b.extend(5u32.to_le_bytes());
        text(&mut b, "Board");
        if version >= 1 {
            text(&mut b, "Maker");
        }
        for t in ["d", "v", "s", "HID: \\\\?\\hid#vid_048d&pid_5711&mi_01"] {
            text(&mut b, t);
        }
        b.extend(2u16.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b.extend(mode("Direct", 0).bytes(version));
        b.extend(mode("Breathing", HAS_OWN_COLORS).bytes(version));
        b.extend(1u16.to_le_bytes());
        text(&mut b, "Zone");
        for v in [1u32, 2, 2, 2] {
            b.extend(v.to_le_bytes());
        }
        b.extend(12u16.to_le_bytes());
        b.extend([0u8; 12]);
        if version >= 4 {
            b.extend(1u16.to_le_bytes());
            text(&mut b, "Seg");
            b.extend([0u8; 12]);
        }
        b.extend(2u16.to_le_bytes());
        b
    }

    #[test]
    fn reads_controllers() {
        for v in [0, 1, 3, 4] {
            let b = controller(v);
            let c = Controller::read(&b, v).unwrap();
            assert_eq!((c.name.as_str(), c.leds, c.active), ("Board", 2, 1));
            assert_eq!(c.modes.len(), 2);
            assert_eq!(c.positions(), [0.0, 0.5]);
            assert_eq!(kind(c.kind), Kind::Keyboard);
            assert_eq!(crow_win32::hid::ids_in(&c.location), Some((0x048D, 0x5711)));
            for n in 0..b.len() {
                assert!(Controller::read(&b[..n], v).is_none());
            }
        }
    }

    /// A made-up server on this PC, what it hears, and a connection to it.
    fn server() -> (Server, TcpStream) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = http::connect(l.local_addr().unwrap().port()).unwrap();
        let s = Server {
            stream,
            version: 4,
            stale: false,
        };
        (s, l.accept().unwrap().0)
    }

    #[test]
    fn no_color_goes_to_another_device() {
        let (s, mut there) = server();
        let mut d = Device {
            info: Info {
                id: "x".into(),
                name: "X".into(),
                kind: Kind::Other,
                lights: vec![0.0],
                via: "",
                note: String::new(),
                windows_too: false,
                consent: false,
            },
            key: "X|there".into(),
            server: Rc::new(RefCell::new(s)),
            index: 1,
            modes: vec![mode("Own", 0), mode("Direct", 0)],
            before: 0,
            direct: false,
        };
        d.show(&[Rgb(1, 2, 3)]).unwrap();
        // Found again, it still goes back to what it showed before us.
        assert_eq!(mode_before("X|there", 1), 0);
        // Something else it says changes nothing; that its devices changed does.
        there.write_all(&header(0, PROTOCOL_VERSION, 4)).unwrap();
        there.write_all(&[4, 0, 0, 0]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        d.show(&[Rgb(1, 2, 4)]).unwrap();
        there.write_all(&header(0, DEVICES_CHANGED, 0)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        for _ in 0..2 {
            assert!(d.show(&[Rgb(1, 2, 5)]).is_err());
        }
        // It was not given back.
        assert!(d.release().is_err());
        assert_eq!(mode_before("X|there", 1), 0);
        let (s, _there) = server();
        d.server = Rc::new(RefCell::new(s));
        d.release().unwrap();
        assert_eq!(mode_before("X|there", 1), 1);
    }

    #[test]
    fn effects_devices_show_themselves() {
        let look = |effect| Look {
            effect,
            color: Rgb(255, 0, 0),
            brightness: 100,
            speed: 100,
        };
        let modes = [
            mode("Direct", 0),
            mode("Breathing", HAS_SPEED | HAS_BRIGHTNESS | HAS_OWN_COLORS),
            mode("Rainbow Wave", HAS_RANDOM | AUTOMATIC_SAVE),
            mode("Spectrum Cycle", HAS_RANDOM),
        ];
        let (i, m) = mode_for(&modes, look(Effect::Breathing)).unwrap();
        assert_eq!(
            (i, m.speed, m.brightness, m.color_mode),
            (1, 0, 4, OWN_COLORS)
        );
        assert_eq!(m.colors, [0xFF]);
        let (i, m) = mode_for(&modes, look(Effect::Cycle)).unwrap();
        assert_eq!((i, m.color_mode), (3, RANDOM));
        // This one would be written to the device's flash.
        assert!(mode_for(&modes, look(Effect::Rainbow)).is_none());
        assert!(mode_for(&modes, look(Effect::Wave)).is_none());
        // Can't be dimmed: shown by us instead.
        let dim = Look {
            brightness: 50,
            ..look(Effect::Cycle)
        };
        assert!(mode_for(&modes, dim).is_none());
    }
}
