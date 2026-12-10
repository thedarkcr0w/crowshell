//! Logitech's mice, keyboards and headsets, by HID++ ([`crate::hidpp`]): plugged in, or behind
//! a Lightspeed, Bolt or Unifying receiver. What can be set follows from the features each one
//! says it has.
//!
//! Where what a feature takes is written down:
//! - Logitech's drafts (0x0003, 0x0005, 0x1000, 0x1B04, 0x2100s, 0x2201, 0x2205, 0x8060, 0x8100):
//!   <https://lekensteyn.nl/files/logitech/>
//! - 0x1001, 0x1004, 0x1F20, 0x2202, 0x8061, and what receivers tell:
//!   <https://github.com/torvalds/linux/blob/master/drivers/hid/hid-logitech-hidpp.c>,
//!   <https://pwr-solaar.github.io/Solaar/capabilities>
//!   <https://github.com/libratbag/libratbag/pull/1896> (MIT)
//! - 0x1B0C, the buttons of the SUPERSTRIKE mice:
//!   <https://github.com/pwr-Solaar/Solaar/pull/3132>,
//!   <https://github.com/kazehana99k/Logitech-PRO-X2-SUPERSTRIKE-Linux-haptics-actuation-control-/blob/main/PROTOCOL.md>

use crow_win32::hid::Device;

use crate::hidpp::{self, Answer, ITSELF, Link, Paths, Talk, Trouble, Usb};
use crate::onboard::{self, Hits, MODE_OWN, MODE_PC, Memory, Profile};
use crate::{
    Battery, Connection, Control, Info, Kind, Peripheral, Result, Section, Setting, Sheet, Value,
};

// Features.
const FIRMWARE: u16 = 0x0003;
const NAME: u16 = 0x0005;
const BATTERY_LEVEL: u16 = 0x1000;
const BATTERY_VOLTAGE: u16 = 0x1001;
const BATTERY: u16 = 0x1004;
const BATTERY_ADC: u16 = 0x1F20;
const KEYS: u16 = 0x1B04;
const CLICKS: u16 = 0x1B0C;
const SMART_SHIFT: u16 = 0x2110;
const SMART_SHIFT_2: u16 = 0x2111;
const WHEEL: u16 = 0x2121;
const THUMB_WHEEL: u16 = 0x2150;
const DPI: u16 = 0x2201;
const DPI_2: u16 = 0x2202;
const SPEED: u16 = 0x2205;
const FN_1: u16 = 0x40A0;
const FN_2: u16 = 0x40A2;
const FN_3: u16 = 0x40A3;
const NO_KEYS: u16 = 0x4521;
const RATE: u16 = 0x8060;
const RATE_2: u16 = 0x8061;
const SIDETONE: u16 = 0x8300;
/// Any of these.
const LIGHTS: [u16; 5] = [0x1300, 0x8070, 0x8071, 0x8080, 0x8081];

const RATES: [&str; 7] = [
    "125 Hz", "250 Hz", "500 Hz", "1000 Hz", "2000 Hz", "4000 Hz", "8000 Hz",
];
const HANDS: [&str; 2] = ["Left", "Right"];
const LIFTS: [&str; 3] = ["Low", "Medium", "High"];

struct Logitech {
    info: Info,
    paths: Paths,
    /// Its number at the receiver, or [`ITSELF`].
    device: u8,
}

pub fn find(devices: &[Device]) -> Vec<Box<dyn Peripheral>> {
    let mut found: Vec<(Logitech, Vec<u16>)> = Vec::new();
    for p in hidpp::speakers(devices) {
        match Usb::open(&p) {
            Ok(mut l) => {
                found.extend(look(&mut l, &p).into_iter().map(|(info, device, others)| {
                    let paths = p.clone();
                    (
                        Logitech {
                            info,
                            paths,
                            device,
                        },
                        others,
                    )
                }))
            }
            Err(e) => eprintln!("Logitech {:04X}: {e}", p.product),
        }
    }
    // A wireless mouse that hangs on its cable is off as far as its receiver goes: it is
    // listed once, as what is plugged in.
    let on: Vec<u16> = found
        .iter()
        .filter(|(l, _)| l.device == ITSELF)
        .flat_map(|(_, products)| products.clone())
        .collect();
    found.retain(|(l, products)| !l.info.off || !products.iter().any(|p| on.contains(p)));
    found
        .into_iter()
        .map(|(l, _)| Box::new(l) as Box<dyn Peripheral>)
        .collect()
}

/// What is there: its number, and the product ids it is known by otherwise.
fn look(l: &mut dyn Link, p: &Paths) -> Vec<(Info, u8, Vec<u16>)> {
    // All receivers are C5xx.
    if p.product >> 8 != 0xC5 {
        return match known(l, ITSELF) {
            Ok((name, kind, battery, products)) => {
                let info = Info {
                    id: p.port.clone(),
                    name: if name.is_empty() {
                        p.name.clone()
                    } else {
                        name
                    },
                    maker: "Logitech".into(),
                    kind,
                    connection: Connection::Cable,
                    usb: (hidpp::VENDOR, p.product),
                    battery,
                    ..Default::default()
                };
                vec![(info, ITSELF, products)]
            }
            Err(_) => Vec::new(),
        };
    }
    paired(l, p.product == BOLT)
        .into_iter()
        .map(|pair| {
            let mut info = Info {
                id: format!("{}#{}", p.port, pair.device),
                name: match pair.name.starts_with("Logitech") {
                    _ if pair.name.is_empty() => "Logitech device".into(),
                    true => pair.name.clone(),
                    false => format!("Logitech {}", pair.name),
                },
                maker: "Logitech".into(),
                kind: pair.kind,
                connection: Connection::Receiver,
                usb: (hidpp::VENDOR, p.product),
                ..Default::default()
            };
            match known(l, pair.device) {
                Ok((name, kind, battery, _)) => {
                    if !name.is_empty() {
                        info.name = name;
                    }
                    if kind != Kind::Other {
                        info.kind = kind;
                    }
                    info.battery = battery;
                }
                Err(Trouble::Off) => info.off = true,
                Err(_) => {} // an old one, of which we only know it is there
            }
            (info, pair.device, vec![pair.product])
        })
        .collect()
}

const BOLT: u16 = 0xC548;

struct Pair {
    device: u8,
    product: u16,
    kind: Kind,
    name: String,
}

/// The devices a receiver knows. It answers this itself: nothing is woken by it.
fn paired(l: &mut dyn Link, bolt: bool) -> Vec<Pair> {
    let mut out = Vec::new();
    for device in 1..=6u8 {
        let (about, named) = match bolt {
            true => ([0x50 + device, 0], [0x60 + device, 1]),
            false => ([0x20 + device - 1, 0], [0x40 + device - 1, 0]),
        };
        let Ok(a) = hidpp::register(l, 0xB5, true, about) else {
            continue;
        };
        if a.len() < 8 {
            continue;
        }
        let name = match hidpp::register(l, 0xB5, true, named) {
            Ok(n) if bolt => text(&n, 2),
            Ok(n) => text(&n, 1),
            Err(_) => String::new(),
        };
        let (product, kind) = match bolt {
            true => (u16::from_be_bytes([a[3], a[2]]), a[1] & 0x0F),
            false => (u16::from_be_bytes([a[3], a[4]]), a[7] & 0x0F),
        };
        if product == 0 {
            continue;
        }
        out.push(Pair {
            device,
            product,
            kind: match kind {
                1 | 3 => Kind::Keyboard,
                2 | 8 | 9 => Kind::Mouse,
                0xD => Kind::Headset,
                _ => Kind::Other,
            },
            name,
        });
    }
    out
}

/// Text after its length, which is at `at`.
fn text(b: &[u8], at: usize) -> String {
    let n = usize::from(*b.get(at).unwrap_or(&0));
    let t = b.get(at + 1..).unwrap_or_default();
    let t = &t[..n.min(t.len())];
    String::from_utf8_lossy(t)
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string()
}

/// Name, kind, battery, and the ids it has on its ways to connect.
type Known = (String, Kind, Option<Battery>, Vec<u16>);

fn known(l: &mut dyn Link, device: u8) -> Answer<Known> {
    let mut t = Talk::new(l, device);
    let (version, _) = t.version()?;
    if version < 2 {
        return Err(Trouble::Missing);
    }
    let (name, kind) = named(&mut t).unwrap_or_default();
    let battery = battery_of(&mut t).unwrap_or(None);
    let products = match device {
        ITSELF => products(&mut t).unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok((name, kind, battery, products))
}

fn named(t: &mut Talk) -> Answer<(String, Kind)> {
    let len = usize::from(t.call(NAME, 0, &[])?[0]).min(64);
    let mut name = Vec::new();
    while name.len() < len {
        let part = t.call(NAME, 1, &[name.len() as u8])?;
        name.extend_from_slice(&part);
    }
    name.truncate(len);
    let kind = match t.call(NAME, 2, &[])?[0] {
        0 | 2 => Kind::Keyboard,
        3..=5 => Kind::Mouse,
        8 => Kind::Headset,
        _ => Kind::Other,
    };
    let name = String::from_utf8_lossy(&name)
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .to_string();
    // The mouse itself spells it like this.
    let name = name.replace("SUPERSTRIIKE", "SUPERSTRIKE");
    Ok((name, kind))
}

/// The product ids of a device: by Bluetooth, by radio, on its cable, as many as it has.
fn products(t: &mut Talk) -> Answer<Vec<u16>> {
    let a = t.call(FIRMWARE, 0, &[])?;
    Ok(a[7..13]
        .chunks(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .filter(|p| *p != 0)
        .collect())
}

/// Whose settings these are: the number the maker gave each single device.
fn unit(t: &mut Talk) -> String {
    match t.call(FIRMWARE, 0, &[]) {
        Ok(a) => a[1..5].iter().map(|b| format!("{b:02x}")).collect(),
        Err(_) => "mouse".into(),
    }
}

fn battery_of(t: &mut Talk) -> Answer<Option<Battery>> {
    let one = |percent: u8, roughly: bool, charging: bool| {
        Ok(Some(Battery {
            percent: percent.min(100),
            roughly,
            charging,
        }))
    };
    if t.has(BATTERY) {
        let can = t.call(BATTERY, 0, &[])?;
        let a = t.call(BATTERY, 1, &[])?;
        let charging = matches!(a[2], 1..=3);
        // Some only say critical, low, good or full, a bit for each.
        return match can[1] & 2 != 0 || a[0] != 0 {
            true => one(a[0], false, charging),
            false => one(
                match a[1] {
                    b if b & 8 != 0 => 95,
                    b if b & 4 != 0 => 55,
                    b if b & 2 != 0 => 15,
                    _ => 5,
                },
                true,
                charging,
            ),
        };
    }
    if t.has(BATTERY_LEVEL) {
        let a = t.call(BATTERY_LEVEL, 0, &[])?;
        let charging = matches!(a[2], 1..=4);
        return match (a[0], a[2]) {
            (0, 3) => one(100, false, true),
            (0, _) => Ok(None), // while charging, some don't know
            (p, _) => one(p, false, charging),
        };
    }
    if t.has(BATTERY_VOLTAGE) {
        let a = t.call(BATTERY_VOLTAGE, 0, &[])?;
        let charging = a[2] & 0x80 != 0;
        return one(full_at(u16::from_be_bytes([a[0], a[1]])), true, charging);
    }
    if t.has(BATTERY_ADC) {
        let a = t.call(BATTERY_ADC, 0, &[])?;
        if a[2] & 1 == 0 {
            return Ok(None);
        }
        let charging = a[2] & 2 != 0;
        return one(full_at(u16::from_be_bytes([a[0], a[1]])), true, charging);
    }
    Ok(None)
}

/// How full a lithium battery is at so many millivolts, roughly (pure; unit tested).
fn full_at(mv: u16) -> u8 {
    const CURVE: [(u16, u8); 12] = [
        (4170, 100),
        (4060, 90),
        (3980, 80),
        (3920, 70),
        (3870, 60),
        (3820, 50),
        (3790, 40),
        (3770, 30),
        (3740, 20),
        (3680, 10),
        (3450, 5),
        (3300, 0),
    ];
    if mv >= CURVE[0].0 {
        return 100;
    }
    for w in CURVE.windows(2) {
        let ((high, p), (low, q)) = (w[0], w[1]);
        if mv >= low {
            let part = u32::from(mv - low) * u32::from(p - q) / u32::from(high - low);
            return q + part as u8;
        }
    }
    0
}

impl Peripheral for Logitech {
    fn info(&self) -> &Info {
        &self.info
    }

    fn battery(&mut self) -> Result<Option<Battery>> {
        let mut l = Usb::open(&self.paths)?;
        let r = battery_of(&mut Talk::new(&mut l, self.device));
        self.info.off = matches!(r, Err(Trouble::Off));
        self.info.battery = r?;
        Ok(self.info.battery)
    }

    fn sheet(&mut self) -> Result<Sheet> {
        let mut l = Usb::open(&self.paths)?;
        let mut t = Talk::new(&mut l, self.device);
        match sheet(&mut t, self.info.kind, g_hub_runs()) {
            Ok(s) => {
                self.info.off = false;
                Ok(s)
            }
            Err(Trouble::Off) => {
                self.info.off = true;
                Err(Trouble::Off.into())
            }
            Err(e) => Err(e.into()),
        }
    }

    fn set(&mut self, id: &str, value: &Value) -> Result<()> {
        let mut l = Usb::open(&self.paths)?;
        Ok(set(&mut Talk::new(&mut l, self.device), id, value)?)
    }
}

/// Logitech's own program is there, which sets devices up as it thinks they should be.
fn g_hub_runs() -> bool {
    let all = crow_win32::procs::snapshot().unwrap_or_default();
    all.iter().any(|p| {
        let exe = p.exe.to_ascii_lowercase();
        exe.starts_with("lghub_agent") || exe.starts_with("logioptionsplus_agent")
    })
}

// --- What can be set --------------------------------------------------------------------------

fn setting(id: &str, title: &str, sub: &str, control: Control) -> Setting {
    Setting {
        id: id.into(),
        title: title.into(),
        sub: sub.into(),
        control,
    }
}

fn choice(options: &[&str], now: Option<usize>) -> Control {
    Control::Choice {
        options: options.iter().map(|o| o.to_string()).collect(),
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

fn section(title: &str, about: &str, settings: Vec<Setting>) -> Section {
    Section {
        title: title.into(),
        about: about.into(),
        folded: false,
        settings,
    }
}

/// A feature the device doesn't have is nothing to set; one it has but refuses to tell of is
/// left out too. Only a device that is gone ends it.
fn lenient<T: Default>(r: Answer<T>) -> Answer<T> {
    match r {
        Err(Trouble::Off) => Err(Trouble::Off),
        r => Ok(r.unwrap_or_default()),
    }
}

fn sheet(t: &mut Talk, kind: Kind, hub: bool) -> Answer<Sheet> {
    t.version()?;
    let mut s = Sheet::default();
    // The mouse's own memory, and the profile in it where we know its form.
    let memory = t
        .has(onboard::FEATURE)
        .then(|| onboard::memory(t))
        .transpose();
    let memory = lenient(memory)?;
    let mode = match memory {
        Some(_) => Some(onboard::mode(t)?),
        None => None,
    };
    let mut profile: Option<Profile> = None;
    let mut why: Option<&'static str> = None;
    if let (Some(m), Some(MODE_OWN)) = (&memory, mode) {
        match lenient(Profile::read(t, m).map(Some))? {
            Some(Ok(p)) => profile = Some(p),
            Some(Err(w)) => why = Some(w),
            None => {}
        }
    }
    let hub_name = match kind {
        _ if memory.is_some() => "G HUB",
        _ => "Logitech's own program",
    };
    match (hub, mode) {
        (true, Some(MODE_OWN)) => s.notes.push(format!(
            "{hub_name} runs too. It leaves the mouse's own memory alone as long as it isn't \
             told to take over."
        )),
        (true, Some(_)) => s.notes.push(format!(
            "{hub_name} runs and sets this mouse up itself: what is changed here it changes \
             back, at the latest when the mouse was off. To have it stay, let the mouse use its \
             own memory (below)."
        )),
        (true, None) => s.notes.push(format!(
            "{hub_name} runs too, and may change back what is set here."
        )),
        (false, Some(MODE_PC)) => s.notes.push(
            "The mouse waits for a program on this PC to set it up. What is changed here lasts \
             until it is switched off; let it use its own memory (below) to have it stay."
                .into(),
        ),
        _ => {}
    }
    s.notes.extend(why.map(String::from));

    let clicks = lenient(clicks(t, profile.as_ref()))?;
    if !clicks.is_empty() {
        s.sections.push(section(
            "Clicks",
            "The two big buttons have no switch in them: the mouse feels how deep they are \
             pressed, and makes the click itself.",
            clicks,
        ));
    }
    let dpi = match &profile {
        Some(p) => profile_dpi(t, p)?,
        None => lenient(live_dpi(t))?,
    };
    let speed = lenient(speed(t))?;
    let mut pointer = dpi;
    pointer.extend(speed);
    if !pointer.is_empty() {
        s.sections.push(section("Pointer", "", pointer));
    }
    let rate = lenient(rates(t, profile.as_ref()))?;
    if !rate.is_empty() {
        s.sections.push(section(
            "Report rate",
            "How often a second the mouse tells where it is. More is smoother, and takes more \
             battery.",
            rate,
        ));
    }
    let buttons = match &profile {
        Some(p) => profile_buttons(p),
        None => lenient(buttons(t, kind))?,
    };
    if !buttons.is_empty() {
        let title = match kind {
            Kind::Keyboard => "Keys",
            _ => "Buttons",
        };
        s.sections.push(section(title, "", buttons));
    }
    let mut wheel = wheel(t)?;
    if let Some(tenths) = profile.as_ref().and_then(Profile::filter) {
        wheel.push(setting(
            "p.filter",
            "Ignore single steps",
            "A step counts only when another one follows within this time (BHOP mode); 0 is off",
            number(0, 1000, 100, i32::from(tenths) * 100, "ms"),
        ));
    }
    if !wheel.is_empty() {
        s.sections.push(section("Wheel", "", wheel));
    }
    let keys = keys(t)?;
    if !keys.is_empty() {
        s.sections.push(section("Keyboard", "", keys));
    }
    if t.has(SIDETONE) {
        let now = lenient(t.call(SIDETONE, 0, &[]))?;
        if let Some(v) = now.first() {
            s.sections.push(section(
                "Microphone",
                "",
                vec![setting(
                    "sidetone",
                    "Hear yourself",
                    "How loud your own voice is in the headset (sidetone)",
                    number(0, 100, 5, i32::from(*v), "%"),
                )],
            ));
        }
    }
    if let Some(p) = &profile {
        let (_, sleep) = p.times();
        s.sections.push(section(
            "Battery",
            "",
            vec![setting(
                "p.sleep",
                "Switch off after",
                "When it isn't moved; the first movement wakes it",
                number(
                    1,
                    60,
                    1,
                    ((i32::from(sleep) + 30) / 60).max(1),
                    if sleep / 60 == 1 { "minute" } else { "minutes" },
                ),
            )],
        ));
    }
    if let (Some(m), Some(mode)) = (&memory, mode) {
        let own = own_memory(t, m, mode, profile.as_ref())?;
        s.sections.push(section("Memory", "", own));
    }
    s.lights = Some(LIGHTS.iter().any(|f| t.has(*f)));
    let facts = lenient(facts(t))?;
    if !facts.is_empty() {
        s.sections.push(section("About", "", facts));
    }
    Ok(s)
}

/// The analog buttons of a SUPERSTRIKE.
fn clicks(t: &mut Talk, profile: Option<&Profile>) -> Answer<Vec<Setting>> {
    let can = t.call(CLICKS, 0, &[])?;
    // Its numbers are in the upper six bits here too.
    let most = |v: u8, usual: i32| match i32::from(v >> 2) {
        0 => usual,
        m => m,
    };
    let (deep, rapid, strong) = (most(can[2], 10), most(can[3], 5), most(can[4], 5));
    let mut out = Vec::new();
    for (i, hand) in HANDS.iter().enumerate() {
        let h = match profile {
            Some(p) if p.has_hits() => p.hits(i),
            _ => Hits::parse(&t.call(CLICKS, 2, &[i as u8])?[1..]),
        };
        out.push(setting(
            &format!("act.{i}"),
            &format!("{hand}: actuation point"),
            "How deep it is pressed until it clicks: 1 is the lightest touch",
            number(1, deep, 1, i32::from(h.actuation), ""),
        ));
        let mut steps = vec!["Off".to_string()];
        steps.extend((1..=rapid).map(|n| n.to_string()));
        out.push(setting(
            &format!("rapid.{i}"),
            &format!("{hand}: rapid trigger"),
            "How little it has to come up to be ready again: 1 is the quickest",
            Control::Choice {
                options: steps,
                now: Some(match h.rapid_on {
                    true => usize::from(h.rapid),
                    false => 0,
                }),
            },
        ));
        let mut steps = vec!["Off".to_string()];
        steps.extend((1..=strong).map(|n| n.to_string()));
        out.push(setting(
            &format!("feel.{i}"),
            &format!("{hand}: click feel"),
            "How strongly it clicks under the finger; stronger takes more battery",
            Control::Choice {
                options: steps,
                now: Some(usize::from(h.haptics)),
            },
        ));
    }
    Ok(out)
}

/// What a sensor can be set to, in order.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Dpis(Vec<u16>);

impl Dpis {
    /// From the list a device tells (pure; unit tested): numbers, and between two of them, from
    /// 0xE000 on, how far apart those in between are. 0 ends it.
    fn parse(words: &[u16]) -> Option<Self> {
        let mut all: Vec<u16> = Vec::new();
        let mut step = None;
        for w in words.iter().copied().take_while(|w| *w != 0) {
            match (w, step.take(), all.last().copied()) {
                (0xE000.., _, _) => step = Some(w & 0x1FFF),
                (w, Some(s @ 1..), Some(from)) if w > from => {
                    let between = (from..=w).step_by(usize::from(s)).skip(1);
                    all.extend(between);
                    if all.last() != Some(&w) {
                        all.push(w);
                    }
                }
                _ => all.push(w),
            }
        }
        all.sort_unstable();
        all.dedup();
        (!all.is_empty()).then_some(Self(all))
    }

    fn most(&self) -> u16 {
        self.0.last().copied().unwrap_or(0)
    }

    /// Few are chosen from; of many, one types a number.
    fn control(&self, now: u16) -> Control {
        match self.0.as_slice() {
            all if all.len() <= 12 => Control::Choice {
                options: all.iter().map(u16::to_string).collect(),
                now: all.iter().position(|d| *d == now),
            },
            all => number(
                i32::from(all[0]),
                i32::from(self.most()),
                50,
                i32::from(now),
                "DPI",
            ),
        }
    }

    /// The one nearest to a number.
    fn nearest(&self, n: i32) -> u16 {
        let far = |d: &&u16| (i32::from(**d) - n).abs();
        self.0.iter().min_by_key(far).copied().unwrap_or(0)
    }

    /// What a [`Value`] for [`Dpis::control`] means.
    fn value(&self, v: &Value) -> Answer<u16> {
        match v {
            Value::Choice(i) => self.0.get(*i).copied().ok_or(Trouble::No(2)),
            Value::Number(n) => Ok(self.nearest(*n)),
            _ => Err(Trouble::No(2)),
        }
    }
}

fn words(b: &[u8]) -> Vec<u16> {
    let (pairs, _) = b.as_chunks::<2>();
    pairs.iter().map(|c| u16::from_be_bytes(*c)).collect()
}

/// What the sensor can be set to.
fn dpis(t: &mut Talk) -> Answer<Dpis> {
    let all = if t.has(DPI_2) {
        let mut bytes = Vec::new();
        for page in 0..32 {
            let a = t.call(DPI_2, 2, &[0, 0, page])?;
            bytes.extend_from_slice(&a[3..]);
            if words(&bytes).contains(&0) {
                break;
            }
        }
        words(&bytes)
    } else {
        let a = t.call(DPI, 1, &[0])?;
        words(&a[1..])
    };
    Dpis::parse(&all).ok_or(Trouble::No(2))
}

fn live_dpi(t: &mut Talk) -> Answer<Vec<Setting>> {
    let mut out = Vec::new();
    if t.has(DPI_2) {
        let can = dpis(t)?;
        let has = t.call(DPI_2, 1, &[0])?[2];
        // Its lift-off distance is left as it is: what its numbers mean isn't certain.
        let a = t.call(DPI_2, 5, &[0])?;
        let w = words(&a[1..9]);
        out.push(setting(
            "dpi.x",
            "DPI",
            "How far the pointer goes for a movement of the mouse",
            can.control(w[0]),
        ));
        if has & 1 != 0 && w[2] != 0 && w[2] != w[0] {
            out.push(setting("dpi.y", "DPI up and down", "", can.control(w[2])));
        }
    } else if t.has(DPI) {
        let can = dpis(t)?;
        let a = t.call(DPI, 2, &[0])?;
        out.push(setting(
            "dpi.x",
            "DPI",
            "How far the pointer goes for a movement of the mouse",
            can.control(u16::from_be_bytes([a[1], a[2]])),
        ));
    }
    Ok(out)
}

/// The DPI stages of the profile in the mouse.
fn profile_dpi(t: &mut Talk, p: &Profile) -> Answer<Vec<Setting>> {
    let most = lenient(dpis(t).map(Some))?.map_or(32_000, |d| i32::from(d.most()));
    let stages: Vec<_> = (0..onboard::STAGE_COUNT).map(|i| p.stage(i)).collect();
    let names: Vec<String> = stages
        .iter()
        .enumerate()
        .map(|(i, s)| match s.x {
            0 => format!("{} (off)", i + 1),
            x => x.to_string(),
        })
        .collect();
    let mut out = Vec::new();
    if let Some(now) = lenient(onboard::stage(t).map(Some))? {
        out.push(setting(
            "p.now",
            "DPI now",
            "The stage in use",
            Control::Choice {
                options: names.clone(),
                now: Some(usize::from(now)).filter(|n| *n < stages.len()),
            },
        ));
    }
    for (i, s) in stages.iter().enumerate() {
        let sub = match (s.x, s.y) {
            (0, _) => "It is left out; type a number to have it".into(),
            (x, y) if x != y => format!("{y} up and down; 0 leaves the stage out"),
            _ => "0 leaves the stage out".into(),
        };
        out.push(setting(
            &format!("p.dpi.{i}"),
            &format!("Stage {}", i + 1),
            &sub,
            number(0, most, 50, i32::from(s.x), "DPI"),
        ));
    }
    out.push(setting(
        "p.first",
        "After it was off",
        "The stage it starts with",
        Control::Choice {
            options: names,
            now: Some(usize::from(p.bytes[onboard::STAGE_FIRST])),
        },
    ));
    let lift = stages.iter().find(|s| s.x != 0).map(|s| s.lift);
    out.push(setting(
        "p.lift",
        "Lift-off distance",
        "How high it is lifted until the pointer stands still",
        choice(
            &LIFTS,
            lift.filter(|l| (1..=3).contains(l))
                .map(|l| usize::from(l) - 1),
        ),
    ));
    Ok(out)
}

fn speed(t: &mut Talk) -> Answer<Vec<Setting>> {
    let a = t.call(SPEED, 0, &[])?;
    let v = u32::from(u16::from_be_bytes([a[0], a[1]]));
    Ok(vec![setting(
        "speed",
        "Pointer speed",
        "The mouse's own; Windows' is on the page before",
        number(20, 200, 5, ((v * 100 + 128) / 256) as i32, "%"),
    )])
}

/// The rates of the feature that starts at 125 Hz, as a list of their numbers.
fn rates_2(t: &mut Talk) -> Answer<Vec<u8>> {
    let a = t.call(RATE_2, 1, &[])?;
    let bits = u16::from_be_bytes([a[0], a[1]]);
    Ok((0..7).filter(|i| bits & 1 << i != 0).collect())
}

/// The rates of the older feature, in milliseconds between two reports.
fn rates_1(t: &mut Talk) -> Answer<Vec<u8>> {
    let bits = t.call(RATE, 0, &[])?[0];
    Ok((0..8)
        .filter(|i| bits & 1 << i != 0)
        .map(|i| i + 1)
        .rev()
        .collect())
}

fn rates(t: &mut Talk, profile: Option<&Profile>) -> Answer<Vec<Setting>> {
    if let Some(p) = profile {
        let (w, c) = (
            p.bytes[onboard::RATE_WIRELESS],
            p.bytes[onboard::RATE_CABLE],
        );
        return Ok(vec![
            setting(
                "p.rate",
                "Wireless",
                "",
                choice(&RATES, Some(usize::from(w))),
            ),
            setting(
                "p.rate.cable",
                "On its cable",
                "",
                choice(&RATES[..4], Some(usize::from(c)).filter(|c| *c < 4)),
            ),
        ]);
    }
    if t.has(RATE_2) {
        let all = rates_2(t)?;
        // Of the two ways it may be connected: on its cable, or by radio.
        let wireless = u8::from(t.device() != ITSELF);
        let now = t.call(RATE_2, 2, &[wireless])?[0];
        let names: Vec<&str> = all.iter().map(|i| RATES[usize::from(*i)]).collect();
        let now = all.iter().position(|i| *i == now);
        return Ok(vec![setting(
            "rate",
            "Report rate",
            "",
            choice(&names, now),
        )]);
    }
    let all = rates_1(t)?;
    let now = t.call(RATE, 1, &[])?[0];
    let names = all.iter().map(|ms| format!("{} Hz", 1000 / u32::from(*ms)));
    let control = Control::Choice {
        options: names.collect(),
        now: all.iter().position(|ms| *ms == now),
    };
    Ok(vec![setting("rate", "Report rate", "", control)])
}

const BUTTONS: [&str; onboard::BUTTON_COUNT] = [
    "Left button",
    "Right button",
    "Wheel",
    "Thumb button at the back",
    "Thumb button in front",
];

fn profile_buttons(p: &Profile) -> Vec<Setting> {
    let actions = onboard::actions();
    BUTTONS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let is = p.button(i);
            let now = actions.iter().position(|a| a.0 == is);
            let sub = match now {
                Some(_) => "",
                None if is == onboard::NOT_SET => "As the mouse came",
                None => "Something set in G HUB, such as a macro",
            };
            setting(
                &format!("p.button.{i}"),
                name,
                sub,
                Control::Choice {
                    options: actions.iter().map(|a| a.1.clone()).collect(),
                    now,
                },
            )
        })
        .collect()
}

/// What a button or key of feature 0x1B04 is called; those of which we don't know it can't be
/// told apart by people and are left out.
fn control_name(id: u16) -> Option<&'static str> {
    Some(match id {
        0x50 => "Left click",
        0x51 => "Right click",
        0x52 => "Middle click",
        0x53 => "Back",
        0x56 => "Forward",
        0x5B => "Wheel to the left",
        0x5D => "Wheel to the right",
        0xC3 => "Gesture button",
        0xC4 => "Wheel button (SmartShift)",
        0xED | 0xFD => "DPI button",
        _ => return None,
    })
}

struct Key {
    id: u16,
    group: u8,
    /// The groups whose task it can take.
    from: u8,
}

/// The buttons that can do another one's task.
fn movable(t: &mut Talk) -> Answer<Vec<Key>> {
    let n = t.call(KEYS, 0, &[])?[0];
    let mut out = Vec::new();
    for i in 0..n.min(64) {
        let a = t.call(KEYS, 1, &[i])?;
        // Those of a mouse that can be changed.
        if a[4] & 1 != 0 {
            out.push(Key {
                id: u16::from_be_bytes([a[0], a[1]]),
                group: a[6],
                from: if a[4] & 0x10 != 0 { a[7] } else { 0 },
            });
        }
    }
    out.retain(|k| control_name(k.id).is_some());
    Ok(out)
}

/// What key `k` can be: itself, and those of the groups it may take.
fn targets<'a>(k: &Key, all: &'a [Key]) -> Vec<&'a Key> {
    all.iter()
        .filter(|o| o.id == k.id || o.group > 0 && k.from & (1 << (o.group - 1).min(7)) != 0)
        .collect()
}

fn buttons(t: &mut Talk, kind: Kind) -> Answer<Vec<Setting>> {
    if kind == Kind::Keyboard || !t.has(KEYS) {
        return Ok(Vec::new());
    }
    let all = movable(t)?;
    let mut out = Vec::new();
    for k in &all {
        let to = targets(k, &all);
        if to.len() < 2 {
            continue;
        }
        let [a, b] = k.id.to_be_bytes();
        let r = t.call(KEYS, 2, &[a, b])?;
        let now = match u16::from_be_bytes([r[3], r[4]]) {
            0 => k.id,
            id => id,
        };
        let names: Vec<&str> = to.iter().filter_map(|o| control_name(o.id)).collect();
        out.push(setting(
            &format!("key.{:x}", k.id),
            control_name(k.id).unwrap_or_default(),
            "",
            choice(&names, to.iter().position(|o| o.id == now)),
        ));
    }
    Ok(out)
}

fn wheel(t: &mut Talk) -> Answer<Vec<Setting>> {
    let mut out = Vec::new();
    let shift = match () {
        _ if t.has(SMART_SHIFT_2) => lenient(t.call(SMART_SHIFT_2, 1, &[]).map(Some))?,
        _ if t.has(SMART_SHIFT) => lenient(t.call(SMART_SHIFT, 0, &[]).map(Some))?,
        _ => None,
    };
    if let Some(a) = shift {
        let now = match (a[0], a[1]) {
            (1, _) => 1,
            (_, 0xFF) => 0,
            _ => 2,
        };
        out.push(setting(
            "shift",
            "The wheel turns",
            "By itself: in steps, and freely when it is spun",
            choice(&["In steps", "Freely", "By itself"], Some(now)),
        ));
        if now == 2 {
            out.push(setting(
                "shift.at",
                "Spin for free turning",
                "How fast it is spun until it turns freely: 1 is slow",
                number(1, 50, 1, i32::from(a[1]).clamp(1, 50), ""),
            ));
        }
    }
    if t.has(WHEEL) {
        let can = lenient(t.call(WHEEL, 0, &[]))?;
        let now = lenient(t.call(WHEEL, 1, &[]))?;
        if let (Some(can), Some(now)) = (can.get(1), now.first()) {
            out.push(setting(
                "wheel.fine",
                "Scroll smoothly",
                "The wheel tells parts of a step too",
                Control::Switch(now & 2 != 0),
            ));
            if can & 8 != 0 {
                out.push(setting(
                    "wheel.turned",
                    "Scroll the other way round",
                    "",
                    Control::Switch(now & 4 != 0),
                ));
            }
        }
    }
    if t.has(THUMB_WHEEL) {
        let a = lenient(t.call(THUMB_WHEEL, 1, &[]))?;
        if let Some(i) = a.get(1) {
            out.push(setting(
                "thumb.turned",
                "Thumb wheel the other way round",
                "",
                Control::Switch(i & 1 != 0),
            ));
        }
    }
    Ok(out)
}

const LOCKED: [&str; 5] = [
    "Caps Lock",
    "Num Lock",
    "Scroll Lock",
    "Insert",
    "Windows key",
];

fn keys(t: &mut Talk) -> Answer<Vec<Setting>> {
    let mut out = Vec::new();
    let turned = match () {
        _ if t.has(FN_1) => lenient(t.call(FN_1, 0, &[]).map(|a| Some(a[0])))?,
        _ if t.has(FN_2) => lenient(t.call(FN_2, 0, &[]).map(|a| Some(a[0])))?,
        _ if t.has(FN_3) => lenient(t.call(FN_3, 0, &[0xFF]).map(|a| Some(a[1])))?,
        _ => None,
    };
    if let Some(on) = turned {
        out.push(setting(
            "fn",
            "F1 to F12 without Fn",
            "Off: the top row is for volume, brightness and so on",
            Control::Switch(on & 1 != 0),
        ));
    }
    if t.has(NO_KEYS) {
        let can = lenient(t.call(NO_KEYS, 0, &[]).map(|a| a[0]))?;
        let off = lenient(t.call(NO_KEYS, 1, &[]).map(|a| a[0]))?;
        for (i, name) in LOCKED.iter().enumerate() {
            if can & 1 << i != 0 {
                out.push(setting(
                    &format!("nokey.{i}"),
                    &format!("{name} does nothing"),
                    "",
                    Control::Switch(off & 1 << i != 0),
                ));
            }
        }
    }
    Ok(out)
}

fn own_memory(
    t: &mut Talk,
    m: &Memory,
    mode: u8,
    profile: Option<&Profile>,
) -> Answer<Vec<Setting>> {
    let mut out = vec![setting(
        "mode",
        "The mouse goes by",
        "Its own memory works on any PC; otherwise it waits for what a program tells it",
        choice(
            &["Its own memory", "Programs (G HUB)"],
            match mode {
                MODE_OWN => Some(0),
                MODE_PC => Some(1),
                _ => None,
            },
        ),
    )];
    if mode != MODE_OWN {
        return Ok(out);
    }
    let list = lenient(onboard::list(t, m))?;
    if list.len() > 1 {
        let now = lenient(onboard::current(t))?;
        out.push(setting(
            "profile",
            "Profile in use",
            "",
            Control::Choice {
                options: list.iter().map(|p| p.1.clone()).collect(),
                now: list.iter().position(|p| p.0 == now),
            },
        ));
    }
    if let Some(p) = profile
        && p.copy(&unit(t)).is_some()
    {
        out.push(setting(
            "p.restore",
            "As it was",
            "The profile as it was before CrowShell changed it first",
            Control::Button {
                label: "Put back".into(),
                twice: true,
            },
        ));
    }
    Ok(out)
}

fn facts(t: &mut Talk) -> Answer<Vec<Setting>> {
    let fact = |title: &str, v: String| setting("", title, "", Control::Fact(v));
    let mut out = Vec::new();
    if let Some(b) = lenient(battery_of(t))? {
        let mut v = format!("{}{} %", if b.roughly { "about " } else { "" }, b.percent);
        if b.charging {
            v.push_str(", charging");
        }
        out.push(fact("Battery", v));
    }
    let a = lenient(t.call(FIRMWARE, 0, &[]))?;
    let Some(n) = a.first() else { return Ok(out) };
    for i in 0..(*n).min(8) {
        let f = lenient(t.call(FIRMWARE, 1, &[i]))?;
        // The main program of the device.
        if f.first().is_some_and(|k| k & 0x0F == 0) && f.len() >= 8 {
            let kind = String::from_utf8_lossy(&f[1..4]).trim().to_string();
            let build = u16::from_be_bytes([f[6], f[7]]);
            out.push(fact(
                "Firmware",
                format!("{kind} {:02X}.{:02X}.{build:04X}", f[4], f[5])
                    .trim()
                    .to_string(),
            ));
        }
    }
    if a[14] & 1 != 0 {
        let s = lenient(t.call(FIRMWARE, 2, &[]))?;
        let s = String::from_utf8_lossy(s.get(..12).unwrap_or_default()).to_string();
        let s = s.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if !s.is_empty() {
            out.push(fact("Serial number", s.to_string()));
        }
    }
    Ok(out)
}

// --- Setting it -------------------------------------------------------------------------------

/// Changes the profile in the mouse's memory.
fn change(t: &mut Talk, f: impl FnOnce(&mut Profile) -> Answer<()>) -> Answer<()> {
    let m = onboard::memory(t)?;
    let was = Profile::read(t, &m)?.map_err(|why| Trouble::Broken(crate::refused(why)))?;
    let mut p = was.clone();
    f(&mut p)?;
    let unit = unit(t);
    p.write(t, &was, &unit)
}

/// The number at the end of an id, such as `p.dpi.3`.
fn last(id: &str, most: usize) -> Answer<usize> {
    let n = id.rsplit('.').next().and_then(|n| n.parse().ok());
    n.filter(|n| *n < most).ok_or(Trouble::No(2))
}

fn set(t: &mut Talk, id: &str, value: &Value) -> Answer<()> {
    let wrong = || Trouble::No(2);
    let as_choice = || match value {
        Value::Choice(c) => Ok(*c),
        _ => Err(wrong()),
    };
    let as_number = || match value {
        Value::Number(n) => Ok(*n),
        _ => Err(wrong()),
    };
    let as_switch = || match value {
        Value::Switch(on) => Ok(*on),
        _ => Err(wrong()),
    };
    let done = |r: Answer<Vec<u8>>| r.map(|_| ());
    match id {
        "mode" => match as_choice()? {
            0 => onboard::use_own(t),
            _ => onboard::set_mode(t, MODE_PC),
        },
        "profile" => {
            let m = onboard::memory(t)?;
            let list = onboard::list(t, &m)?;
            let p = list.get(as_choice()?).ok_or_else(wrong)?;
            onboard::set_current(t, p.0)
        }
        _ if id.starts_with("act.") || id.starts_with("rapid.") || id.starts_with("feel.") => {
            let hand = last(id, 2)?;
            let now = t.call(CLICKS, 2, &[hand as u8])?;
            let mut h = Hits::parse(&now[1..]);
            if id.starts_with("act.") {
                h.actuation = as_number()?.clamp(1, 63) as u8;
            } else if id.starts_with("rapid.") {
                let step = as_choice()?.min(63) as u8;
                h.rapid_on = step > 0;
                h.rapid = if step > 0 { step } else { h.rapid.max(1) };
            } else {
                h.haptics = as_choice()?.min(63) as u8;
            }
            let b = h.bytes([now[1], now[2], now[3]]);
            done(t.call(CLICKS, 1, &[hand as u8, b[0], b[1], b[2]]))?;
            // It holds until the mouse reads its profile again, where it is kept too.
            if t.has(onboard::FEATURE) && onboard::mode(t)? == MODE_OWN {
                let m = onboard::memory(t)?;
                if Profile::read(t, &m)?.is_ok_and(|p| p.has_hits()) {
                    return change(t, |p| {
                        p.set_hits(hand, h);
                        Ok(())
                    });
                }
            }
            Ok(())
        }
        "p.now" => onboard::set_stage(t, as_choice()? as u8),
        "p.first" => {
            let i = as_choice()?;
            change(t, |p| {
                if i >= onboard::STAGE_COUNT || p.stage(i).x == 0 {
                    return Err(Trouble::Broken(crate::refused(
                        "that stage is left out: give it a number first",
                    )));
                }
                p.bytes[onboard::STAGE_FIRST] = i as u8;
                Ok(())
            })
        }
        "p.lift" => {
            let lift = as_choice()?.min(2) as u8 + 1;
            change(t, |p| {
                p.set_lift(lift);
                Ok(())
            })
        }
        "p.filter" => {
            let tenths = (as_number()?.clamp(0, 1000) / 100) as u8;
            change(t, |p| {
                p.set_filter(tenths);
                Ok(())
            })
        }
        "p.rate" | "p.rate.cable" => {
            let rate = as_choice()?;
            let (at, most) = match id {
                "p.rate" => (onboard::RATE_WIRELESS, RATES.len()),
                _ => (onboard::RATE_CABLE, 4),
            };
            if rate >= most {
                return Err(wrong());
            }
            change(t, |p| {
                p.bytes[at] = rate as u8;
                Ok(())
            })
        }
        "p.sleep" => {
            let minutes = as_number()?.clamp(1, 60) as u16;
            change(t, |p| {
                p.set_sleep(minutes * 60);
                Ok(())
            })
        }
        "p.restore" => {
            let unit = unit(t);
            change(t, |p| {
                let copy = p.copy(&unit).ok_or(Trouble::No(2))?;
                *p = copy;
                Ok(())
            })
        }
        _ if id.starts_with("p.dpi.") => {
            let i = last(id, onboard::STAGE_COUNT)?;
            let n = as_number()?;
            let dpi = match n {
                n if n <= 0 => 0,
                n => dpis(t)?.value(&Value::Number(n))?,
            };
            change(t, |p| {
                if dpi == 0 && usize::from(p.bytes[onboard::STAGE_FIRST]) == i {
                    return Err(Trouble::Broken(crate::refused(
                        "the mouse starts with that stage: let it start with another one first",
                    )));
                }
                p.set_stage(i, dpi);
                Ok(())
            })
        }
        _ if id.starts_with("p.button.") => {
            let i = last(id, onboard::BUTTON_COUNT)?;
            let actions = onboard::actions();
            let action = actions.get(as_choice()?).ok_or_else(wrong)?.0;
            change(t, |p| {
                p.set_button(i, action);
                let any_left =
                    (0..onboard::BUTTON_COUNT).any(|b| p.button(b) == onboard::LEFT_CLICK);
                match any_left {
                    true => Ok(()),
                    false => Err(Trouble::Broken(crate::refused(
                        "one button has to stay the left click",
                    ))),
                }
            })
        }
        "dpi.x" | "dpi.y" => {
            if !t.has(DPI_2) {
                let d = dpis(t)?.value(value)?.to_be_bytes();
                return done(t.call(DPI, 3, &[0, d[0], d[1]]));
            }
            let a = t.call(DPI_2, 5, &[0])?;
            let w = words(&a[1..9]);
            let (mut x, mut y, lift) = (w[0], w[2], a[9]);
            let alike = x == y || y == 0;
            match id {
                "dpi.y" => y = dpis(t)?.value(value)?,
                _ => {
                    x = dpis(t)?.value(value)?;
                    if alike {
                        y = x;
                    }
                }
            }
            let (x, y) = (x.to_be_bytes(), y.to_be_bytes());
            done(t.call(DPI_2, 6, &[0, x[0], x[1], y[0], y[1], lift]))
        }
        "speed" => {
            let v = (as_number()?.clamp(20, 200) * 256 / 100) as u16;
            done(t.call(SPEED, 1, &v.to_be_bytes()))
        }
        "rate" => {
            let i = as_choice()?;
            if t.has(RATE_2) {
                let r = *rates_2(t)?.get(i).ok_or_else(wrong)?;
                return done(t.call(RATE_2, 3, &[r]));
            }
            let r = *rates_1(t)?.get(i).ok_or_else(wrong)?;
            done(t.call(RATE, 2, &[r]))
        }
        _ if id.starts_with("key.") => {
            let key = u16::from_str_radix(&id[4..], 16).map_err(|_| wrong())?;
            let all = movable(t)?;
            let k = all.iter().find(|k| k.id == key).ok_or_else(wrong)?;
            let to = targets(k, &all).get(as_choice()?).ok_or_else(wrong)?.id;
            let ([a, b], [c, d]) = (key.to_be_bytes(), to.to_be_bytes());
            done(t.call(KEYS, 3, &[a, b, 0, c, d]))
        }
        "shift" | "shift.at" => {
            let (feature, read, write) = match t.has(SMART_SHIFT_2) {
                true => (SMART_SHIFT_2, 1, 2),
                false => (SMART_SHIFT, 0, 1),
            };
            let now = t.call(feature, read, &[])?;
            let kept = match now[1] {
                at @ 1..=50 => at,
                _ => 16,
            };
            // Turns freely, or in steps; how fast it is spun until it turns freely; 0: as it is.
            let (mode, at) = match (id, value) {
                ("shift", Value::Choice(0)) => (2, 0xFF),
                ("shift", Value::Choice(1)) => (1, 0),
                ("shift", Value::Choice(2)) => (2, kept),
                (_, Value::Number(n)) => (2, (*n).clamp(1, 50) as u8),
                _ => return Err(wrong()),
            };
            done(t.call(feature, write, &[mode, at, 0]))
        }
        "wheel.fine" | "wheel.turned" => {
            let now = t.call(WHEEL, 1, &[])?[0];
            let bit = if id == "wheel.fine" { 2 } else { 4 };
            let to = if as_switch()? { now | bit } else { now & !bit };
            done(t.call(WHEEL, 2, &[to]))
        }
        "thumb.turned" => {
            let now = t.call(THUMB_WHEEL, 1, &[])?;
            done(t.call(THUMB_WHEEL, 2, &[now[0], u8::from(as_switch()?)]))
        }
        "fn" => {
            let on = u8::from(as_switch()?);
            match () {
                _ if t.has(FN_1) => done(t.call(FN_1, 1, &[on])),
                _ if t.has(FN_2) => done(t.call(FN_2, 1, &[on])),
                _ => done(t.call(FN_3, 1, &[0xFF, on])),
            }
        }
        _ if id.starts_with("nokey.") => {
            let bit = 1u8 << last(id, LOCKED.len())?;
            let now = t.call(NO_KEYS, 1, &[])?[0];
            let to = if as_switch()? { now | bit } else { now & !bit };
            done(t.call(NO_KEYS, 2, &[to]))
        }
        "sidetone" => done(t.call(SIDETONE, 1, &[as_number()?.clamp(0, 100) as u8])),
        _ => Err(Trouble::Missing),
    }
}

#[cfg(test)]
#[path = "logitech_tests.rs"]
mod tests;
