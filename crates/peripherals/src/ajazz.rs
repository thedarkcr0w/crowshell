//! AJAZZ's mice of the AJ179 family: the AJ179 APEX, by its 2.4 GHz receiver or its cable.
//!
//! The commands are those of the maker's web driver for this family (GearHub); what they are
//! was worked out, and tried on a real AJ179 APEX, for the user's own program VectorShift, and
//! by the OpenMouse project (<https://github.com/OpenMouse-Project/mouse-protocol>). They are
//! feature reports of 64 bytes: a command, what goes with it, and in byte 7 a checksum over
//! the first seven. A receiver passes them on to the mouse, and has to be asked whether it is
//! ready to, and whether the mouse has answered.
//!
//! Only the AJ179 APEX is changed; others of the family are only read. The commands that
//! reset the mouse or start its firmware update are not here, on purpose.

use std::time::Duration;

use crow_win32::hidio;

use crate::mchose::keys::{self, Action};
use crate::{
    Battery, Connection, Control, Device, Info, Kind, Peripheral, Result, Section, Setting, Sheet,
    Value, refused,
};

const VENDOR: u16 = 0x3151;
/// Product ids, and whether they are receivers: the 8K receiver, the cable, and the receiver
/// of the AJ179 Pro.
const PRODUCTS: [(u16, bool); 3] = [(0x5007, true), (0x402E, false), (0x402D, true)];
/// What an AJ179 APEX says it is.
const APEX: u32 = 1852;

const LEN: usize = 64;
type Report = [u8; LEN];

/// What can be asked.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Get {
    Firmware = 0x80,
    Model = 0x8F,
    Keys = 0xD0,
    Options = 0xD3,
    Dpi = 0xD4,
}

/// What can be told.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Put {
    Profile = 0x05,
    Key = 0x50,
    Options = 0x53,
    Dpi = 0x54,
}

/// For the receiver: the mouse is meant (its dock could be); how things are; the answer, please.
const SELECT: [u8; 2] = [0xF6, 0x05];
const STATUS: u8 = 0xF7;
const ANSWER: u8 = 0xFC;

/// Polling rates in Hz, and what the mouse calls them.
const RATES: [(u32, u8); 7] = [
    (125, 8),
    (250, 4),
    (500, 2),
    (1000, 1),
    (2000, 132),
    (4000, 130),
    (8000, 129),
];
/// How many of them work by cable.
const BY_CABLE: usize = 4;
const LIFT: [&str; 3] = ["0.7 mm", "1 mm", "2 mm"];
const EFFECTS: [&str; 6] = ["Off", "Still", "Breathing", "Rainbow", "Wave", "Snake"];
const SLEEP: [(u16, &str); 6] = [
    (15, "15 seconds"),
    (30, "30 seconds"),
    (60, "1 minute"),
    (120, "2 minutes"),
    (300, "5 minutes"),
    (600, "10 minutes"),
];
const PROFILES: u8 = 8;
const STAGES: usize = 8;
const DPI: (u16, u16) = (50, 42_000);

/// The mouse's buttons that can do something else, and where they are. The left one stays what
/// it is: without it there would be no way back.
const BUTTONS: [(&str, usize); 5] = [
    ("Right button", 1),
    ("Wheel button", 2),
    ("Forward button", 3),
    ("Back button", 4),
    ("DPI button", 5),
];

const CLICKS: [(&str, [u8; 4]); 7] = [
    ("Left click", [1, 0, 0xF0, 0]),
    ("Right click", [1, 0, 0xF1, 0]),
    ("Middle click", [1, 0, 0xF2, 0]),
    ("Back", [1, 0, 0xF3, 0]),
    ("Forward", [1, 0, 0xF4, 0]),
    ("Next speed", [20, 0, 0, 0]),
    ("Nothing", [0, 0, 0, 0]),
];

/// The collection the mouse is set up through.
fn port_of(d: &Device) -> Option<bool> {
    let known = PRODUCTS.iter().find(|(p, _)| *p == d.product);
    known
        .filter(|_| d.vendor == VENDOR && (d.usage_page, d.usage) == (0xFFFF, 2))
        .map(|(_, receiver)| *receiver)
}

pub fn find(devices: &[Device]) -> Vec<Box<dyn Peripheral>> {
    devices
        .iter()
        .filter_map(|d| port_of(d).map(|receiver| (d, receiver)))
        .map(|(d, receiver)| Box::new(Mouse::new(d, receiver)) as Box<dyn Peripheral>)
        .collect()
}

/// A command with its checksum.
fn framed(bytes: &[u8]) -> Report {
    let mut r = [0; LEN];
    r[..bytes.len()].copy_from_slice(bytes);
    r[7] = !r[..7].iter().fold(0u8, |s, b| s.wrapping_add(*b));
    r
}

// --- Talking -----------------------------------------------------------------------------------

/// What reports go through: the mouse, or a made-up one in tests.
trait Port {
    fn send(&mut self, r: &Report) -> Result<()>;
    fn receive(&mut self) -> Result<Report>;
    fn pause(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

impl Port for hidio::Channel {
    fn send(&mut self, r: &Report) -> Result<()> {
        self.set_feature(&[&[0], &r[..]].concat())
    }

    fn receive(&mut self) -> Result<Report> {
        let b = self.get_feature(0, LEN + 1)?;
        let b = b.get(1..).and_then(|b| b.try_into().ok());
        b.ok_or_else(|| refused("the mouse doesn't answer"))
    }
}

/// How a receiver is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Status {
    /// The mouse has answered.
    answered: bool,
    /// It can be asked something.
    ready: bool,
    /// The mouse is on, and awake.
    there: bool,
    battery: u8,
}

impl Status {
    fn of(r: &Report) -> Self {
        Self {
            answered: r[0] == 1,
            battery: r[2],
            there: r[4] == 0,
            ready: r[5] == 1,
        }
    }
}

struct Link<P> {
    port: P,
    receiver: bool,
}

impl<P: Port> Link<P> {
    /// Opens a conversation.
    fn new(mut port: P, receiver: bool) -> Result<Self> {
        if receiver {
            port.send(&raw(&SELECT))?;
            port.pause(50);
        }
        Ok(Self { port, receiver })
    }

    fn status(&mut self) -> Result<Status> {
        self.port.send(&raw(&[STATUS]))?;
        self.port.pause(10);
        Ok(Status::of(&self.port.receive()?))
    }

    fn wait(&mut self, right: impl Fn(&Status) -> bool) -> Result<()> {
        let mut there = true;
        for _ in 0..16 {
            self.port.pause(50);
            let s = self.status()?;
            if right(&s) {
                return Ok(());
            }
            there = s.there;
        }
        Err(refused(match there {
            true => "the receiver doesn't answer",
            false => "the mouse is asleep; move it and try again",
        }))
    }

    fn get(&mut self, what: Get, of: u8) -> Result<Report> {
        let ask = framed(&[what as u8, of]);
        // Another program may be talking to it too, and get the answer meant for us.
        for _ in 0..3 {
            if self.receiver {
                self.wait(|s| s.ready)?;
                self.port.send(&ask)?;
                self.wait(|s| s.answered)?;
                self.port.send(&raw(&[ANSWER]))?;
            } else {
                self.port.send(&ask)?;
            }
            self.port.pause(10);
            let r = self.port.receive()?;
            // What buttons do comes without a head.
            let right = match what {
                Get::Keys => r[..4] == CLICKS[0].1,
                w => r[0] == w as u8,
            };
            if right {
                return Ok(r);
            }
        }
        Err(refused("the mouse doesn't answer; move it and try again"))
    }

    fn put(&mut self, what: Put, bytes: &[u8]) -> Result<()> {
        let r = framed(&[&[what as u8], bytes].concat());
        if self.receiver {
            self.wait(|s| s.ready)?;
        }
        self.port.send(&r)?;
        self.port.pause(150);
        Ok(())
    }

    fn model(&mut self) -> Result<u32> {
        let r = self.get(Get::Model, 0)?;
        Ok(u32::from_le_bytes([r[1], r[2], r[3], r[4]]))
    }

    fn firmware(&mut self) -> Result<String> {
        let r = self.get(Get::Firmware, 0)?;
        Ok(format!("{}.{:02x}", r[2], r[1]))
    }

    fn load(&mut self) -> Result<Settings> {
        let options = self.get(Get::Options, 0)?;
        let profile = options[8];
        Ok(Settings {
            options,
            dpi: self.get(Get::Dpi, profile)?,
            keys: self.get(Get::Keys, profile)?,
        })
    }

    /// Writes what is different, and looks whether the mouse kept it.
    fn save(&mut self, before: &Settings, after: &Settings) -> Result<()> {
        let kept = |yes: bool| match yes {
            true => Ok(()),
            false => Err(refused("the mouse didn't keep it; move it and try again")),
        };
        let profile = before.options[8];
        if after.options[8] != profile {
            self.put(Put::Profile, &[after.options[8]])?;
            return kept(self.get(Get::Options, 0)?[8] == after.options[8]);
        }
        if before.options != after.options {
            // All of it, from what it has now.
            let mut now = self.get(Get::Options, 0)?;
            if now[8] != profile {
                return Err(refused("another profile was chosen on the mouse"));
            }
            let ours: Vec<usize> = (8..LEN)
                .filter(|&i| before.options[i] != after.options[i])
                .collect();
            for &i in &ours {
                now[i] = after.options[i];
            }
            // As the web driver writes these two.
            (now[17], now[18]) = (255, 8);
            self.put(Put::Options, &now[1..])?;
            let seen = self.get(Get::Options, 0)?;
            kept(ours.iter().all(|&i| seen[i] == after.options[i]))?;
        }
        if before.dpi != after.dpi {
            self.put(Put::Dpi, &after.dpi[1..])?;
            let seen = self.get(Get::Dpi, profile)?;
            kept(seen[8..] == after.dpi[8..] && seen[1..4] == after.dpi[1..4])?;
        }
        for i in 1..BUTTONS.len() + 1 {
            let at = 4 * i..4 * i + 4;
            if before.keys[at.clone()] == after.keys[at.clone()] {
                continue;
            }
            let mut b = vec![profile, i as u8, 0, 0, 0, 0, 0];
            b.extend_from_slice(&after.keys[at.clone()]);
            self.put(Put::Key, &b)?;
            kept(self.get(Get::Keys, profile)?[at.clone()] == after.keys[at])?;
        }
        Ok(())
    }
}

/// A command for the receiver, which has no checksum.
fn raw(bytes: &[u8]) -> Report {
    let mut r = [0; LEN];
    r[..bytes.len()].copy_from_slice(bytes);
    r
}

// --- What it is set to -------------------------------------------------------------------------

/// Bits of [`Settings::flags`].
const LIGHT_OFF: u16 = 1;
const RIPPLE: u16 = 1 << 2;
const SAVE_POWER: u16 = 1 << 4;

/// The answers of the mouse, as they came.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Settings {
    options: Report,
    dpi: Report,
    keys: Report,
}

/// One of the speeds one goes through with the DPI button.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Stage {
    x: u16,
    y: u16,
    color: (u8, u8, u8),
}

impl Settings {
    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.options[at], self.options[at + 1]])
    }

    fn set_word(&mut self, at: usize, n: u16) {
        self.options[at..at + 2].copy_from_slice(&n.to_le_bytes());
    }

    fn flag(&self, bit: u16) -> bool {
        self.word(12) & bit != 0
    }

    fn set_flag(&mut self, bit: u16, on: bool) {
        let w = self.word(12);
        self.set_word(12, if on { w | bit } else { w & !bit });
    }

    /// How many stages there is room for, and how many are used.
    fn room(&self) -> usize {
        usize::from(self.dpi[3]).min(STAGES)
    }

    fn used(&self) -> usize {
        (0..self.room())
            .find(|i| self.stage(*i).x == 0)
            .unwrap_or(self.room())
    }

    fn active(&self) -> usize {
        usize::from(self.dpi[2])
    }

    fn stage(&self, i: usize) -> Stage {
        let word = |at: usize| u16::from_le_bytes([self.dpi[at], self.dpi[at + 1]]);
        let c = 40 + 3 * i;
        Stage {
            x: word(8 + 2 * i),
            y: word(24 + 2 * i),
            color: (self.dpi[c], self.dpi[c + 1], self.dpi[c + 2]),
        }
    }

    fn set_stage(&mut self, i: usize, s: Stage) {
        self.dpi[8 + 2 * i..10 + 2 * i].copy_from_slice(&s.x.to_le_bytes());
        self.dpi[24 + 2 * i..26 + 2 * i].copy_from_slice(&s.y.to_le_bytes());
        let c = 40 + 3 * i;
        self.dpi[c..c + 3].copy_from_slice(&[s.color.0, s.color.1, s.color.2]);
    }

    /// Uses `n` stages: new ones are twice as fast as the one before, those that go are empty.
    fn use_stages(&mut self, n: usize) {
        for i in 1..self.room() {
            let mut s = self.stage(i);
            if i >= n {
                (s.x, s.y) = (0, 0);
            } else if s.x == 0 {
                let before = self.stage(i - 1);
                s.x = dpi(i32::from(before.x) * 2);
                s.y = dpi(i32::from(before.y) * 2);
            }
            self.set_stage(i, s);
        }
        if self.active() >= n {
            self.dpi[2] = 0;
        }
    }

    fn key(&self, i: usize) -> [u8; 4] {
        [0, 1, 2, 3].map(|n| self.keys[4 * i + n])
    }
}

/// A speed the sensor can do: steps of 50, above 30000 of 100.
fn dpi(n: i32) -> u16 {
    let n = n.clamp(DPI.0.into(), DPI.1.into());
    let step = if n > 30_000 { 100 } else { 50 };
    ((n + step / 2) / step * step) as u16
}

/// What a button can be made to do: clicks, then keys.
fn doings() -> Vec<(String, [u8; 4])> {
    let clicks = CLICKS.iter().map(|(n, b)| (n.to_string(), *b));
    let keys = keys::all().filter(|(_, a)| a.0 == 0x10 && a.2 != 0);
    clicks
        .chain(keys.map(|(n, a)| (n, [0, a.1, a.2, 0])))
        .collect()
}

/// What a button does now that is not among those.
fn other(b: [u8; 4]) -> String {
    match b {
        [0, mods, key, 0] => Action(0x10, mods, key).name(),
        _ => "Something else".into(),
    }
}

fn setting(id: impl Into<String>, title: &str, sub: &str, control: Control) -> Setting {
    Setting {
        id: id.into(),
        title: title.into(),
        sub: sub.into(),
        control,
    }
}

fn section(title: &str, settings: Vec<Setting>) -> Section {
    Section {
        title: title.into(),
        settings,
        ..Default::default()
    }
}

fn choice<S: ToString>(options: impl Iterator<Item = S>, now: Option<usize>) -> Control {
    Control::Choice {
        options: options.map(|o| o.to_string()).collect(),
        now,
    }
}

fn number(least: i32, most: i32, step: i32, now: i32, unit: &'static str) -> Control {
    Control::Number {
        least,
        most,
        step,
        now,
        unit,
    }
}

fn sheet(s: &Settings, receiver: bool) -> Sheet {
    let o = &s.options;
    let stages: Vec<Stage> = (0..s.used()).map(|i| s.stage(i)).collect();
    let mut speeds = vec![setting(
        "active",
        "Speed now",
        "The DPI button goes through them",
        choice(
            stages.iter().map(|t| format!("{} DPI", t.x)),
            Some(s.active()).filter(|a| *a < stages.len()),
        ),
    )];
    for (i, t) in stages.iter().enumerate() {
        let name = format!("Speed {}", i + 1);
        let range = |now: u16| number(DPI.0.into(), DPI.1.into(), 50, now.into(), "DPI");
        if t.x == t.y {
            speeds.push(setting(format!("dpi.{i}"), &name, "", range(t.x)));
        } else {
            speeds.push(setting(format!("x.{i}"), &name, "Sideways", range(t.x)));
            speeds.push(setting(format!("y.{i}"), &name, "Up and down", range(t.y)));
        }
    }
    let most = s.room() as i32;
    speeds.push(setting(
        "stages",
        "How many speeds",
        "",
        number(1, most.max(1), 1, stages.len().max(1) as i32, ""),
    ));
    let colors = stages.iter().enumerate().map(|(i, t)| {
        let (r, g, b) = t.color;
        let name = format!("Speed {}: {} DPI", i + 1, t.x);
        setting(
            format!("color.{i}"),
            &name,
            "The light shows it for a moment",
            Control::Color(r, g, b),
        )
    });
    let colors = Section {
        folded: true,
        ..section("Colors of the speeds", colors.collect())
    };

    let rates = &RATES[..if receiver { RATES.len() } else { BY_CABLE }];
    let sleep = s.word(44);
    let mut sleeps: Vec<String> = SLEEP.iter().map(|(_, n)| n.to_string()).collect();
    let mut now = SLEEP.iter().position(|(n, _)| *n == sleep);
    if now.is_none() {
        sleeps.push(match sleep {
            0 => "Never".into(),
            n => format!("{n} seconds"),
        });
        now = Some(SLEEP.len());
    }
    let mouse = vec![
        setting(
            "rate",
            "Polling rate",
            "How often it tells the PC. Fast uses up the battery sooner",
            choice(
                rates.iter().map(|(hz, _)| format!("{hz} Hz")),
                rates.iter().position(|(_, n)| *n == o[9]),
            ),
        ),
        setting(
            "lift",
            "Lift-off",
            "How high it is lifted before the pointer stands still",
            choice(
                LIFT.iter(),
                Some(usize::from(o[52])).filter(|n| *n < LIFT.len()),
            ),
        ),
        setting(
            "debounce",
            "Wait for a click to settle",
            "Against clicks that come twice",
            number(1, 10, 1, o[10].into(), "ms"),
        ),
        setting(
            "snap",
            "Straighten lines",
            "Nearly straight moves become straight",
            Control::Switch(o[53] == 1),
        ),
        setting(
            "ripple",
            "Smooth fast speeds",
            "Less trembling at a high DPI",
            Control::Switch(s.flag(RIPPLE)),
        ),
        setting(
            "power",
            "Save the battery",
            "The sensor works less hard",
            Control::Switch(s.flag(SAVE_POWER)),
        ),
        setting(
            "sleep",
            "Goes to sleep after",
            "",
            choice(sleeps.iter(), now),
        ),
        setting(
            "profile",
            "Profile",
            "Kept on the mouse",
            choice(
                1..=PROFILES,
                Some(usize::from(o[8])).filter(|n| *n < PROFILES.into()),
            ),
        ),
    ];

    let doings = doings();
    let buttons = BUTTONS.iter().map(|(name, i)| {
        let b = s.key(*i);
        let mut options: Vec<String> = doings.iter().map(|(n, _)| n.clone()).collect();
        let now = doings.iter().position(|(_, d)| *d == b).unwrap_or_else(|| {
            options.push(other(b));
            doings.len()
        });
        setting(
            format!("button.{i}"),
            name,
            "",
            choice(options.iter(), Some(now)),
        )
    });
    let buttons = Section {
        about: "The left button stays what it is.".into(),
        folded: true,
        ..section("Buttons", buttons.collect())
    };

    let on = !s.flag(LIGHT_OFF);
    let mut lights = vec![setting("light", "Light", "", Control::Switch(on))];
    if on {
        lights.extend([
            setting(
                "effect",
                "Effect",
                "",
                choice(
                    EFFECTS.iter(),
                    Some(usize::from(o[24])).filter(|n| *n < EFFECTS.len()),
                ),
            ),
            setting(
                "brightness",
                "Brightness",
                "",
                number(0, 4, 1, o[26].into(), ""),
            ),
            setting(
                "speed",
                "Speed",
                "",
                number(0, 4, 1, 4 - i32::from(o[25].min(4)), ""),
            ),
            setting("color", "Color", "", Control::Color(o[28], o[29], o[30])),
        ]);
    }
    Sheet {
        sections: vec![
            section("Speed of the pointer", speeds),
            section("Mouse", mouse),
            section("Light", lights),
            buttons,
            colors,
        ],
        ..Default::default()
    }
}

/// Changes one of the things of [`sheet`]; `false` when there is no such thing.
fn change(s: &mut Settings, id: &str, value: &Value) -> bool {
    let (what, n) = id.split_once('.').unwrap_or((id, ""));
    let n = n.parse().unwrap_or(0usize);
    let stage = n < s.used();
    match (what, value) {
        ("active", Value::Choice(i)) if *i < s.used() => s.dpi[2] = *i as u8,
        ("dpi" | "x" | "y", Value::Number(v)) if stage => {
            let mut t = s.stage(n);
            if what != "y" {
                t.x = dpi(*v);
            }
            if what != "x" {
                t.y = dpi(*v);
            }
            s.set_stage(n, t);
        }
        ("stages", Value::Number(v)) if (1..=s.room() as i32).contains(v) => {
            s.use_stages(*v as usize);
        }
        ("color", Value::Color(r, g, b)) if id.contains('.') && stage => {
            let mut t = s.stage(n);
            t.color = (*r, *g, *b);
            s.set_stage(n, t);
        }
        ("rate", Value::Choice(i)) if *i < RATES.len() => s.options[9] = RATES[*i].1,
        ("lift", Value::Choice(i)) if *i < LIFT.len() => s.options[52] = *i as u8,
        ("debounce", Value::Number(v)) => s.options[10] = (*v).clamp(1, 10) as u8,
        ("snap", Value::Switch(on)) => s.options[53] = (*on).into(),
        ("ripple", Value::Switch(on)) => s.set_flag(RIPPLE, *on),
        ("power", Value::Switch(on)) => s.set_flag(SAVE_POWER, *on),
        ("sleep", Value::Choice(i)) if *i < SLEEP.len() => {
            // Two timers, which the web driver sets to the same.
            s.set_word(40, SLEEP[*i].0);
            s.set_word(44, SLEEP[*i].0);
        }
        // The one that isn't in the list is what it is.
        ("sleep", Value::Choice(i)) => return *i == SLEEP.len(),
        ("profile", Value::Choice(i)) if *i < PROFILES.into() => s.options[8] = *i as u8,
        ("button", Value::Choice(i)) if BUTTONS.iter().any(|b| b.1 == n) => {
            if let Some((_, b)) = doings().get(*i) {
                s.keys[4 * n..4 * n + 4].copy_from_slice(b);
            }
        }
        ("light", Value::Switch(on)) => s.set_flag(LIGHT_OFF, !on),
        ("effect", Value::Choice(i)) if *i < EFFECTS.len() => s.options[24] = *i as u8,
        ("brightness", Value::Number(v)) => s.options[26] = (*v).clamp(0, 4) as u8,
        ("speed", Value::Number(v)) => s.options[25] = 4 - (*v).clamp(0, 4) as u8,
        ("color", Value::Color(r, g, b)) if id == "color" => {
            s.options[27] = 7; // one color, as the web driver writes it
            s.options[28..31].copy_from_slice(&[*r, *g, *b]);
        }
        _ => return false,
    }
    true
}

// --- The mouse ---------------------------------------------------------------------------------

struct Mouse {
    info: Info,
    receiver: bool,
}

impl Mouse {
    fn new(d: &Device, receiver: bool) -> Self {
        let mut m = Self {
            info: Info {
                id: d.path.clone(),
                name: "AJAZZ mouse".into(),
                maker: "AJAZZ".into(),
                kind: Kind::Mouse,
                connection: match receiver {
                    true => Connection::Receiver,
                    false => Connection::Cable,
                },
                usb: (d.vendor, d.product),
                ..Default::default()
            },
            receiver,
        };
        // The receiver knows without asking the mouse, which may sleep on.
        match m.open().and_then(|mut l| l.status()) {
            Ok(s) if receiver => m.heard(s),
            Err(_) if receiver => m.info.off = true,
            _ => {}
        }
        // The name the receiver has as a USB device ("AJAZZ 2.4G 8K") is not the mouse's.
        if d.product != 0x402D {
            m.info.name = "AJ179 APEX".into();
        }
        m
    }

    fn open(&self) -> Result<Link<hidio::Channel>> {
        Link::new(hidio::Channel::open(&self.info.id)?, self.receiver)
    }

    fn heard(&mut self, s: Status) {
        self.info.off = !s.there;
        self.info.battery = (s.there && (1..=100).contains(&s.battery)).then_some(Battery {
            percent: s.battery,
            roughly: false,
            charging: false, // it doesn't say
        });
    }
}

impl Peripheral for Mouse {
    fn info(&self) -> &Info {
        &self.info
    }

    fn battery(&mut self) -> Result<Option<Battery>> {
        if self.receiver {
            let s = self.open()?.status()?;
            self.heard(s);
        }
        Ok(self.info.battery)
    }

    fn sheet(&mut self) -> Result<Sheet> {
        let mut l = self.open()?;
        let model = l.model()?;
        if let Ok(f) = l.firmware() {
            self.info.facts = vec![("Firmware".into(), f)];
        }
        if model != APEX {
            return Ok(Sheet {
                notes: vec![format!(
                    "CrowShell doesn't know this model ({model}) yet, and leaves it alone."
                )],
                ..Default::default()
            });
        }
        Ok(sheet(&l.load()?, self.receiver))
    }

    fn set(&mut self, id: &str, value: &Value) -> Result<()> {
        let mut l = self.open()?;
        if l.model()? != APEX {
            return Err(refused("this model isn't known yet"));
        }
        let before = l.load()?;
        let mut after = before.clone();
        if !change(&mut after, id, value) {
            return Err(refused("it can't be set to that"));
        }
        l.save(&before, &after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers of an AJ179 APEX.
    const DPI_ANSWER: &str = "D4 00 00 08 00 00 00 2B BC 02 00 00 00 00 00 00 00 00 00 00 00 00 \
        00 00 BC 02 00 00 00 00 00 00 00 00 00 00 00 00 00 00 FF 00 00 00 FF 00 00 00 FF 00 FF FF \
        FF FF 00 FF 00 FF FF 00 00 00 FF 00";
    const OPTIONS_ANSWER: &str = "D3 00 00 00 00 00 00 2C 00 82 02 00 00 00 0C 01 01 00 00 00 00 \
        00 00 00 03 03 04 07 FF 00 00 00 00 00 00 00 00 00 00 00 14 00 05 00 14 00 05 00 00 00 64 \
        64 01 00 00 00 00 00 00 00 00 00 00 00";
    const KEYS_ANSWER: &str = "01 00 F0 00 01 00 F1 00 01 00 F2 00 01 00 F4 00 01 00 F3 00 14 00 \
        00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 F9 01 \
        01 00 F9 FF 01 00 F5 01 01 00 F5 FF";

    fn report(t: &str) -> Report {
        let b: Vec<u8> = t
            .split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect();
        b.try_into().unwrap()
    }

    fn settings() -> Settings {
        Settings {
            options: report(OPTIONS_ANSWER),
            dpi: report(DPI_ANSWER),
            keys: report(KEYS_ANSWER),
        }
    }

    #[test]
    fn checksums() {
        assert_eq!(framed(&[0x8F])[7], 0x70);
        assert_eq!(framed(&[0xD4])[7], 0x2B);
        assert_eq!(framed(&[0xD3])[7], 0x2C);
        assert_eq!(framed(&[0x50, 1, 3])[7], 255 - 0x54);
    }

    #[test]
    fn reads_what_it_is_set_to() {
        let s = settings();
        let first = Stage {
            x: 700,
            y: 700,
            color: (255, 0, 0),
        };
        assert_eq!((s.room(), s.used(), s.active()), (8, 1, 0));
        assert_eq!(s.stage(0), first);
        assert_eq!(s.word(44), 20);
        assert!(!s.flag(RIPPLE) && !s.flag(LIGHT_OFF) && !s.flag(SAVE_POWER));
        assert_eq!(
            Status::of(&raw(&[1, 0, 87, 0, 0, 1])),
            Status {
                answered: true,
                ready: true,
                there: true,
                battery: 87
            }
        );
    }

    #[test]
    fn all_of_the_sheet_can_be_set() {
        let mut s = settings();
        s.use_stages(3);
        assert_eq!((s.used(), s.stage(1).x, s.stage(2).x), (3, 1400, 2800));
        let sheet = sheet(&s, true);
        let mut ids = std::collections::HashSet::new();
        for x in sheet.sections.iter().flat_map(|x| &x.settings) {
            assert!(ids.insert(x.id.clone()), "{} twice", x.id);
            let (value, same) = match &x.control {
                Control::Switch(on) => (Value::Switch(!on), Value::Switch(*on)),
                Control::Choice { options, now } => {
                    let now = now.unwrap();
                    assert!(now < options.len());
                    (Value::Choice(usize::from(now == 0)), Value::Choice(now))
                }
                Control::Number {
                    least, step, now, ..
                } => {
                    let n = if now > least { now - step } else { now + step };
                    (Value::Number(n), Value::Number(*now))
                }
                Control::Color(r, g, b) => (Value::Color(*r, *g, b ^ 9), Value::Color(*r, *g, *b)),
                _ => panic!("{}", x.id),
            };
            let mut t = s.clone();
            assert!(change(&mut t, &x.id, &same), "{}", x.id);
            assert_eq!(t, s, "{}", x.id);
            assert!(change(&mut t, &x.id, &value), "{}", x.id);
            assert_ne!(t, s, "{}", x.id);
        }
        let mut t = s.clone();
        assert!(!change(&mut t, "dpi.5", &Value::Number(800)));
        assert!(!change(&mut t, "button.0", &Value::Choice(1)));
        assert!(!change(&mut t, "bogus", &Value::Press));
        assert_eq!(t, s);
    }

    #[test]
    fn speeds_are_ones_it_can_do() {
        assert_eq!(dpi(725), 750);
        assert_eq!(dpi(1), 50);
        assert_eq!(dpi(99_999), 42_000);
        assert_eq!(dpi(30_149), 30_100);
        // A speed that goes is gone, and the one in use is one there is.
        let mut s = settings();
        s.use_stages(4);
        s.dpi[2] = 3;
        s.use_stages(2);
        assert_eq!(
            (s.used(), s.active(), s.stage(2).x, s.stage(3).y),
            (2, 0, 0, 0)
        );
        assert_eq!(s.stage(2).color, settings().stage(2).color);
    }

    #[test]
    fn finds_the_right_collection() {
        let d = Device {
            vendor: 0x3151,
            product: 0x5007,
            usage_page: 0xFFFF,
            usage: 2,
            ..Default::default()
        };
        assert_eq!(port_of(&d), Some(true));
        let cable = Device {
            product: 0x402E,
            ..d.clone()
        };
        assert_eq!(port_of(&cable), Some(false));
        assert_eq!(port_of(&Device { usage: 1, ..d }), None);
    }

    /// A mouse behind a receiver.
    struct Pretend {
        s: Settings,
        model: u32,
        answer: Report,
        got: Report,
        asked: bool,
        sent: Vec<u8>,
        asleep: bool,
    }

    impl Port for Pretend {
        fn send(&mut self, r: &Report) -> Result<()> {
            self.sent.push(r[0]);
            let checked = || assert_eq!(r[7], framed(&r[..7])[7]);
            match r[0] {
                0xF6 => assert_eq!(r[1], 5),
                STATUS => {
                    let there = u8::from(self.asleep);
                    let ready = u8::from(!self.asleep);
                    self.got = raw(&[self.asked.into(), 0, 64, 0, there, ready]);
                }
                ANSWER => {
                    self.got = self.answer;
                    self.asked = false;
                }
                0x80 | 0x8F | 0xD0 | 0xD3 | 0xD4 => {
                    checked();
                    self.asked = true;
                    self.answer = match r[0] {
                        0x80 => raw(&[0x80, 3, 3]),
                        0x8F => {
                            let [a, b, c, d] = self.model.to_le_bytes();
                            raw(&[0x8F, a, b, c, d])
                        }
                        0xD0 => self.s.keys,
                        0xD3 => self.s.options,
                        _ => self.s.dpi,
                    };
                }
                0x05 => {
                    checked();
                    self.s.options[8] = r[1];
                }
                0x50 => {
                    checked();
                    let at = 4 * usize::from(r[2]);
                    self.s.keys[at..at + 4].copy_from_slice(&r[8..12]);
                }
                0x53 => {
                    checked();
                    assert_eq!((r[17], r[18]), (255, 8));
                    self.s.options[8..].copy_from_slice(&r[8..]);
                    (self.s.options[17], self.s.options[18]) = (0, 0);
                }
                0x54 => {
                    checked();
                    self.s.dpi[1..].copy_from_slice(&r[1..]);
                }
                n => panic!("command {n:02X}"),
            }
            Ok(())
        }

        fn receive(&mut self) -> Result<Report> {
            Ok(self.got)
        }

        fn pause(&mut self, _: u64) {}
    }

    fn pretend(asleep: bool) -> Link<Pretend> {
        let p = Pretend {
            s: settings(),
            model: APEX,
            answer: [0; LEN],
            got: [0; LEN],
            asked: false,
            sent: Vec::new(),
            asleep,
        };
        Link::new(p, true).unwrap()
    }

    #[test]
    fn talks_through_the_receiver() {
        let mut l = pretend(false);
        assert_eq!(l.status().unwrap().battery, 64);
        assert_eq!(l.model().unwrap(), APEX);
        assert_eq!(l.firmware().unwrap(), "3.03");
        let before = l.load().unwrap();
        assert_eq!(before, settings());
        // Nothing but questions until now.
        assert!(l.port.sent.iter().all(|c| *c >= 0x80));
        for (id, value) in [
            ("dpi.0", Value::Number(1600)),
            ("rate", Value::Choice(3)),
            ("button.4", Value::Choice(6)),
            ("profile", Value::Choice(2)),
        ] {
            let now = l.load().unwrap();
            let mut after = now.clone();
            assert!(change(&mut after, id, &value));
            l.save(&now, &after).unwrap();
        }
        let s = &l.port.s;
        assert_eq!((s.stage(0).x, s.options[9], s.options[8]), (1600, 1, 2));
        assert_eq!(s.key(4), [0; 4]);
        // The rest is as it was.
        assert_eq!(s.options[10..17], before.options[10..17]);
        assert_eq!(s.options[19..], before.options[19..]);
    }

    #[test]
    fn says_when_the_mouse_sleeps() {
        let mut l = pretend(true);
        assert!(!l.status().unwrap().there);
        let e = l.load().unwrap_err();
        assert!(e.message().contains("asleep"), "{}", e.message());
    }

    /// Asks the real one, and changes nothing.
    #[test]
    #[ignore = "needs the mouse"]
    fn reads_the_real_one() {
        for mut m in find(&crow_win32::hid::devices()) {
            println!("{:#?}", m.info());
            match m.sheet() {
                Ok(s) => println!("{s:#?}"),
                Err(e) => println!("{}", e.message()),
            }
        }
    }
}
