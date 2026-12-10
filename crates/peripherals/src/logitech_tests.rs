//! What can be set on Logitech's devices, on made-up ones: nothing here talks to a real one.

use std::collections::VecDeque;
use std::time::Duration;

use core::result::Result;

use super::*;
use crate::onboard::tests::sample;

/// A SUPERSTRIKE behind a receiver.
struct Fake {
    out: VecDeque<Vec<u8>>,
    features: Vec<u16>,
    off: bool,
    mode: u8,
    clicks: [[u8; 3]; 2],
    profile: Vec<u8>,
    /// Sector 1 as it is being written.
    writing: Option<Vec<u8>>,
    /// Its memory doesn't keep what is written.
    broken: bool,
    /// There is no profile in it.
    empty: bool,
    dpi: [u8; 5],
    key: (u16, u16),
    shift: [u8; 2],
    busy: u8,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            out: VecDeque::new(),
            features: vec![
                0,
                1,
                FIRMWARE,
                NAME,
                BATTERY,
                DPI_2,
                CLICKS,
                RATE_2,
                onboard::FEATURE,
            ],
            off: false,
            mode: MODE_OWN,
            clicks: [[5 << 2, 2 << 2 | 1, 3 << 2], [4 << 2, 5 << 2, 0]],
            profile: sample().bytes,
            writing: None,
            broken: false,
            empty: false,
            dpi: [0x06, 0x40, 0x06, 0x40, 1],
            key: (0, 0),
            shift: [2, 10],
            busy: 0,
        }
    }
}

const NAMED: &str = "PRO X2 SUPERSTRIIKE";

impl Fake {
    fn answer(&mut self, feature: u16, function: u8, a: &[u8]) -> Result<Vec<u8>, u8> {
        let sector = u16::from_be_bytes([a[0], a[1]]);
        Ok(match (feature, function) {
            (0, 0) => {
                let at = self.features.iter().position(|f| *f == sector);
                vec![at.unwrap_or(0) as u8]
            }
            (0, 1) => vec![4, 2, a[2]],
            (FIRMWARE, 0) => vec![1, 0xBB, 0xD3, 0x40, 0xE5, 0, 0, 0x40, 0xBD, 0xC0, 0xA8],
            (FIRMWARE, 1) => vec![0, b'M', b'P', b'M', 0x42, 0, 0, 0x11],
            (NAME, 0) => vec![NAMED.len() as u8],
            (NAME, 1) => NAMED.as_bytes()[a[0] as usize..]
                .iter()
                .copied()
                .take(16)
                .collect(),
            (NAME, 2) => vec![3],
            (BATTERY, 0) => vec![0x0F, 3],
            (BATTERY, 1) => vec![82, 8, 0],
            (DPI_2, 1) => vec![0, 5, 3],
            (DPI_2, 2) => vec![0, 0, a[2], 0, 100, 0xE0, 50, 0xAF, 0xC8],
            (DPI_2, 5) => {
                let d = self.dpi;
                vec![0, d[0], d[1], 3, 32, d[2], d[3], 3, 32, d[4]]
            }
            (DPI_2, 6) => {
                self.dpi.copy_from_slice(&a[1..6]);
                vec![]
            }
            (CLICKS, 0) => vec![0, 3, 40, 20, 20, 1],
            (CLICKS, 1) => {
                // As the mouse does: the number has to be there, and not more than it knows.
                if a[1] < 4 || a[1] > 40 || a[2] < 4 || a[2] > 21 || a[3] > 20 {
                    return Err(2);
                }
                self.clicks[a[0] as usize].copy_from_slice(&a[1..4]);
                a[..4].to_vec()
            }
            (CLICKS, 2) => {
                let c = self.clicks[a[0] as usize];
                vec![a[0], c[0], c[1], c[2]]
            }
            (RATE_2, 1) => vec![0, 0x7F],
            (RATE_2, 2) if a[0] == 1 => vec![6],
            (onboard::FEATURE, 0) => vec![1, 8, 1, 2, 1, 5, 16, 0, 255],
            (onboard::FEATURE, 1) => {
                self.mode = a[0];
                vec![]
            }
            (onboard::FEATURE, 2) => vec![self.mode],
            (onboard::FEATURE, 3) if sector == 1 => {
                self.clicks = [0, 1].map(|i| {
                    let b = &self.profile[0x26 + 3 * i..];
                    [b[0], b[1], b[2]]
                });
                vec![]
            }
            (onboard::FEATURE, 4) => vec![0, 1],
            (onboard::FEATURE, 5) => {
                let from = usize::from(u16::from_be_bytes([a[2], a[3]]));
                let mut table = vec![0xFF; 255];
                if !self.empty {
                    table[..8].copy_from_slice(&[0, 1, 1, 0xFF, 0, 2, 1, 0xFF]);
                }
                let crc = onboard::checksum(&table[..253]).to_be_bytes();
                table[253..].copy_from_slice(&crc);
                let s = match sector {
                    0 => &table,
                    _ => &self.profile,
                };
                s.get(from..from + 16).ok_or(2)?.to_vec()
            }
            (onboard::FEATURE, 6) => {
                assert_eq!(a[..6], [0, 1, 0, 0, 0, 255]);
                self.writing = Some(Vec::new());
                vec![]
            }
            (onboard::FEATURE, 7) => {
                self.writing.as_mut().ok_or(2)?.extend_from_slice(a);
                vec![]
            }
            (onboard::FEATURE, 8) => {
                let mut w = self.writing.take().ok_or(2)?;
                w.truncate(255);
                if !self.broken {
                    self.profile = w;
                }
                vec![]
            }
            (onboard::FEATURE, 11) => vec![1],
            (onboard::FEATURE, 12) => vec![],
            // A mouse with buttons that can be moved about, and a wheel.
            (KEYS, 0) => vec![3],
            (KEYS, 1) => match a[0] {
                0 => vec![0, 0x50, 0, 0x38, 1, 0, 1, 1],
                1 => vec![0, 0x53, 0, 0x3C, 0x31, 0, 2, 3],
                _ => vec![0, 0x56, 0, 0x3E, 0x31, 0, 2, 3],
            },
            (KEYS, 2) => {
                let [x, y] = match sector == self.key.0 {
                    true => self.key.1.to_be_bytes(),
                    false => [0, 0],
                };
                vec![a[0], a[1], 0, x, y]
            }
            (KEYS, 3) => {
                assert_eq!(a[2], 0);
                self.key = (sector, u16::from_be_bytes([a[3], a[4]]));
                vec![]
            }
            (SMART_SHIFT, 0) => vec![self.shift[0], self.shift[1], 10],
            (SMART_SHIFT, 1) => {
                // 0 leaves it as it is.
                for (is, to) in self.shift.iter_mut().zip(a) {
                    if *to != 0 {
                        *is = *to;
                    }
                }
                vec![]
            }
            _ => return Err(7),
        })
    }
}

impl Link for Fake {
    fn send(&mut self, r: &[u8]) -> Result<(), crate::Error> {
        // What another program asked is heard too, and an event.
        self.out
            .push_back(vec![0x11, r[1], r[2], r[3] ^ 0x07, 9, 9, 9]);
        self.out.push_back(vec![0x11, r[1], 6, 0, 1, 2, 3]);
        if r[0] == 0x10 {
            // The receiver itself.
            let a: &[u8] = match (r[2], r[3], r[4]) {
                (0x83, 0xB5, 0x20) => &[0x20, 8, 8, 0x40, 0xBD, 0x11, 0, 2, 0xB1],
                (0x83, 0xB5, 0x40) => b"\x40\x0EX2 SUPERSTRIKE",
                _ => {
                    self.out.push_back(vec![0x10, 0xFF, 0x8F, r[2], r[3], 9, 0]);
                    return Ok(());
                }
            };
            let mut o = vec![0x11, 0xFF, r[2], r[3]];
            o.extend_from_slice(a);
            self.out.push_back(o);
            return Ok(());
        }
        if self.off {
            self.out.push_back(vec![0x10, r[1], 0x8F, r[2], r[3], 9, 0]);
            return Ok(());
        }
        if self.busy > 0 {
            self.busy -= 1;
            self.out.push_back(vec![0x11, r[1], 0xFF, r[2], r[3], 8, 0]);
            return Ok(());
        }
        let feature = self.features.get(r[2] as usize).copied().unwrap_or(0xFFFF);
        let o = match self.answer(feature, r[3] >> 4, &r[4..]) {
            Ok(a) => {
                let mut o = vec![0x11, r[1], r[2], r[3]];
                o.extend_from_slice(&a);
                o.resize(20, 0);
                o
            }
            Err(e) => vec![0x11, r[1], 0xFF, r[2], r[3], e, 0],
        };
        self.out.push_back(o);
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> Result<Vec<Vec<u8>>, crate::Error> {
        Ok(self.out.pop_front().into_iter().collect())
    }
}

fn receiver() -> Paths {
    Paths {
        product: 0xC54D,
        name: "USB Receiver".into(),
        port: "port".into(),
        ..Default::default()
    }
}

#[test]
fn finds_the_mouse() {
    let found = look(&mut Fake::default(), &receiver());
    let (info, device, products) = &found[0];
    assert_eq!(found.len(), 1);
    assert_eq!(
        (info.name.as_str(), info.kind),
        ("PRO X2 SUPERSTRIKE", Kind::Mouse)
    );
    assert_eq!((*device, products.as_slice()), (1, &[0x40BD][..]));
    assert_eq!(
        info.battery.map(|b| (b.percent, b.charging)),
        Some((82, false))
    );
    assert!(!info.off);
}

#[test]
fn a_mouse_that_is_off() {
    let mut f = Fake {
        off: true,
        ..Default::default()
    };
    let found = look(&mut f, &receiver());
    let info = &found[0].0;
    assert!(info.off && info.battery.is_none());
    assert_eq!(
        (info.name.as_str(), info.kind),
        ("Logitech X2 SUPERSTRIKE", Kind::Mouse)
    );
    let r = sheet(&mut Talk::new(&mut f, 1), Kind::Mouse, false);
    assert!(matches!(r, Err(Trouble::Off)));
}

#[test]
fn busy_is_asked_again() {
    let mut f = Fake {
        busy: 2,
        ..Default::default()
    };
    assert!(Talk::new(&mut f, 1).version().is_ok());
}

fn get<'a>(s: &'a Sheet, id: &str) -> &'a Control {
    let all = s.sections.iter().flat_map(|s| &s.settings);
    &all.into_iter().find(|s| s.id == id).expect(id).control
}

#[test]
fn what_a_superstrike_has() {
    let mut f = Fake::default();
    let s = sheet(&mut Talk::new(&mut f, 1), Kind::Mouse, false).unwrap();
    let titles: Vec<_> = s.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Clicks",
            "Pointer",
            "Report rate",
            "Buttons",
            "Wheel",
            "Battery",
            "Memory",
            "About"
        ]
    );
    assert!(s.notes.is_empty());
    assert_eq!(*get(&s, "act.0"), number(1, 10, 1, 5, ""));
    let levels = ["Off", "1", "2", "3", "4", "5"];
    assert_eq!(*get(&s, "rapid.0"), choice(&levels, Some(2)));
    assert_eq!(*get(&s, "rapid.1"), choice(&levels, Some(0)));
    assert_eq!(*get(&s, "feel.0"), choice(&levels, Some(3)));
    assert_eq!(*get(&s, "p.dpi.1"), number(0, 45_000, 50, 1600, "DPI"));
    assert_eq!(*get(&s, "p.rate"), choice(&RATES, Some(6)));
    assert_eq!(*get(&s, "profile"), choice(&["Games", "Games"], Some(0)));
    let Control::Choice { options, now } = get(&s, "p.button.3") else {
        panic!()
    };
    assert_eq!(options[now.unwrap()], "Back");
    // The PC sets it up: what there is to set is the mouse's own.
    f.mode = MODE_PC;
    let s = sheet(&mut Talk::new(&mut f, 1), Kind::Mouse, true).unwrap();
    assert!(s.notes[0].contains("G HUB"));
    assert_eq!(*get(&s, "dpi.x"), number(100, 45_000, 50, 1600, "DPI"));
    assert_eq!(*get(&s, "rate"), choice(&RATES, Some(6)));
}

#[test]
fn clicks_are_set_and_kept() {
    let mut f = Fake::default();
    let mut t = Talk::new(&mut f, 1);
    set(&mut t, "act.0", &Value::Number(2)).unwrap();
    set(&mut t, "rapid.1", &Value::Choice(1)).unwrap();
    set(&mut t, "rapid.0", &Value::Choice(0)).unwrap();
    set(&mut t, "feel.1", &Value::Choice(5)).unwrap();
    let want = [[2 << 2, 2 << 2, 3 << 2], [4 << 2, 1 << 2 | 1, 5 << 2]];
    assert_eq!(f.clicks, want);
    // In the profile too, and nothing else there is different.
    assert_eq!(f.profile[0x26..0x2C], want.concat());
    let was = sample().bytes;
    let other: Vec<usize> = (0..253)
        .filter(|i| !(0x26..0x2C).contains(i) && f.profile[*i] != was[*i])
        .collect();
    assert!(other.is_empty());
    let crc = onboard::checksum(&f.profile[..253]).to_be_bytes();
    assert_eq!(f.profile[253..], crc);
    let _ = std::fs::remove_dir_all(onboard::tests::folder());
}

#[test]
fn buttons_and_stages_are_set() {
    let mut f = Fake::default();
    let mut t = Talk::new(&mut f, 1);
    let nothing = onboard::actions()
        .iter()
        .position(|a| a.1 == "Nothing")
        .unwrap();
    set(&mut t, "p.button.4", &Value::Choice(nothing)).unwrap();
    // The last left click stays, and so does the stage it starts with.
    assert!(set(&mut t, "p.button.0", &Value::Choice(nothing)).is_err());
    assert!(set(&mut t, "p.dpi.1", &Value::Number(0)).is_err());
    assert!(set(&mut t, "p.first", &Value::Choice(4)).is_err());
    set(&mut t, "p.dpi.4", &Value::Number(6_410)).unwrap();
    set(&mut t, "p.first", &Value::Choice(4)).unwrap();
    set(&mut t, "p.rate", &Value::Choice(3)).unwrap();
    set(&mut t, "p.lift", &Value::Choice(0)).unwrap();
    set(&mut t, "p.sleep", &Value::Number(10)).unwrap();
    let p = Profile {
        format: 8,
        sector: 1,
        bytes: f.profile.clone(),
    };
    assert_eq!(p.button(4), [0x80, 0, 0xFF, 0xFF]);
    assert_eq!((p.stage(4).x, p.stage(4).lift), (6_400, 1));
    assert_eq!((p.bytes[0], p.bytes[2], p.times().1), (3, 4, 600));
    assert!(p.makes_sense());
    // All of it is taken back.
    let mut t = Talk::new(&mut f, 1);
    let s = sheet(&mut t, Kind::Mouse, false).unwrap();
    assert!(matches!(get(&s, "p.restore"), Control::Button { .. }));
    set(&mut t, "p.restore", &Value::Press).unwrap();
    assert_eq!(f.profile, sample().bytes);
    let _ = std::fs::remove_dir_all(onboard::tests::folder());
}

#[test]
fn a_memory_that_keeps_nothing_is_said_so() {
    let mut f = Fake {
        broken: true,
        ..Default::default()
    };
    let r = set(&mut Talk::new(&mut f, 1), "p.rate", &Value::Choice(3));
    assert!(matches!(r, Err(Trouble::Broken(_))));
    let _ = std::fs::remove_dir_all(onboard::tests::folder());
}

#[test]
fn by_the_pc_only_the_mouse_itself_is_set() {
    let mut f = Fake {
        mode: MODE_PC,
        ..Default::default()
    };
    let mut t = Talk::new(&mut f, 1);
    set(&mut t, "act.1", &Value::Number(9)).unwrap();
    set(&mut t, "dpi.x", &Value::Number(812)).unwrap();
    assert_eq!(f.clicks[1][0], 9 << 2);
    assert_eq!(f.profile, sample().bytes);
    assert_eq!(f.dpi, [0x03, 0x20, 0x03, 0x20, 1]); // 800 both ways
    let mut t = Talk::new(&mut f, 1);
    set(&mut t, "mode", &Value::Choice(0)).unwrap();
    assert_eq!(f.mode, MODE_OWN);
    // Without a profile its buttons might do nothing.
    let mut f = Fake {
        mode: MODE_PC,
        empty: true,
        ..Default::default()
    };
    let r = set(&mut Talk::new(&mut f, 1), "mode", &Value::Choice(0));
    assert!(r.is_err() && f.mode == MODE_PC);
}

#[test]
fn an_office_mouse() {
    let mut f = Fake {
        features: vec![0, 1, BATTERY, KEYS, SMART_SHIFT],
        ..Default::default()
    };
    let mut t = Talk::new(&mut f, 1);
    set(&mut t, "key.53", &Value::Choice(2)).unwrap(); // Back does Forward
    set(&mut t, "shift", &Value::Choice(0)).unwrap();
    let s = sheet(&mut t, Kind::Mouse, false).unwrap();
    let three = ["Left click", "Back", "Forward"];
    assert_eq!(*get(&s, "key.53"), choice(&three, Some(2)));
    assert_eq!(*get(&s, "key.56"), choice(&three, Some(2)));
    let turns = ["In steps", "Freely", "By itself"];
    assert_eq!(*get(&s, "shift"), choice(&turns, Some(0)));
    set(&mut t, "shift.at", &Value::Number(20)).unwrap();
    set(&mut t, "shift", &Value::Choice(1)).unwrap();
    assert_eq!(f.shift, [1, 20]);
}

#[test]
fn what_a_sensor_can() {
    // To 1000 in steps of 50, then of 100.
    let range = Dpis::parse(&[100, 0xE000 + 50, 1000, 0xE000 + 100, 25_600, 0, 7]).unwrap();
    let set = |n| range.value(&Value::Number(n)).unwrap();
    assert_eq!((set(812), set(50), set(99_999)), (800, 100, 25_600));
    assert_eq!((set(951), set(1060), range.0.len()), (950, 1100, 19 + 246));
    assert_eq!(range.control(800), number(100, 25_600, 50, 800, "DPI"));
    let some = Dpis::parse(&[400, 800, 1600, 0]).unwrap();
    assert_eq!(some.value(&Value::Choice(1)).unwrap(), 800);
    assert!(some.value(&Value::Choice(3)).is_err());
    assert!(Dpis::parse(&[0]).is_none());
}

#[test]
fn volts_and_percent() {
    assert_eq!((full_at(4200), full_at(3000)), (100, 0));
    assert_eq!((full_at(3820), full_at(4060)), (50, 90));
    assert!((10..20).contains(&full_at(3700)));
}
