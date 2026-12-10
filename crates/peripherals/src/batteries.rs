//! How full the batteries of everything that is connected are.
//!
//! The dock asks for this in a process of its own that ends right after ([`read`] there,
//! [`write`] and [`parse`] in between): what it takes to ask doesn't stay in the dock.

use crow_win32::{battery, gamepad, power};

use crate::{Battery, Connection, Info, Kind};

/// Everything that is on and has a battery.
pub fn read() -> Vec<Info> {
    let devices = crow_win32::hid::devices();
    let mut out: Vec<Info> = Vec::new();
    for p in crate::known(&devices) {
        let i = p.info();
        if !i.off && i.battery.is_some() {
            out.push(i.clone());
        }
    }
    let one = |name: String, kind, percent: u8, roughly, charging| Info {
        name,
        kind,
        battery: Some(Battery {
            percent,
            roughly,
            charging,
        }),
        ..Default::default()
    };
    for f in battery::bluetooth() {
        let kind = match f.kind {
            battery::Kind::Mouse => Kind::Mouse,
            battery::Kind::Keyboard => Kind::Keyboard,
            battery::Kind::Headset => Kind::Headset,
            battery::Kind::Other => Kind::Other,
        };
        out.push(Info {
            connection: Connection::Bluetooth,
            ..one(f.name, kind, f.percent, false, false)
        });
    }
    for d in &devices {
        // Those that were asked in their own way, or by Windows, are there already.
        let there = |i: &Info| i.usb == (d.vendor, d.product) || i.name == d.name;
        if d.name.is_empty() || out.iter().any(there) {
            continue;
        }
        if let Some(percent) = battery::strength(d) {
            out.push(Info {
                usb: (d.vendor, d.product),
                ..one(d.name.clone(), Kind::Other, percent, false, false)
            });
        }
    }
    for p in gamepad::connected() {
        // Four steps, of which the lowest is all but empty.
        if let gamepad::Battery::Level(n) = p.battery {
            let percent = [5, 30, 60, 100][usize::from(n.min(3))];
            out.push(one(p.name, Kind::Controller, percent, true, false));
        }
    }
    let own = power::status();
    if let Some(percent) = own.battery {
        out.push(one(
            "This PC".into(),
            Kind::Battery,
            percent,
            false,
            own.charging,
        ));
    }
    out.sort_by_key(|i| rank(i.kind));
    out
}

fn rank(k: Kind) -> u8 {
    match k {
        Kind::Mouse => 0,
        Kind::Keyboard => 1,
        Kind::Headset => 2,
        Kind::Controller => 3,
        Kind::Other => 4,
        Kind::Battery => 5,
    }
}

/// A line for each device.
pub fn write(all: &[Info]) -> String {
    let line = |i: &Info| {
        let b = i.battery?;
        let name = i.name.replace(['\t', '\r', '\n'], " ");
        let (about, charging) = (u8::from(b.roughly), u8::from(b.charging));
        let percent = b.percent;
        let kind = rank(i.kind);
        Some(format!("{kind}\t{percent}\t{about}\t{charging}\t{name}\n"))
    };
    all.iter().filter_map(line).collect()
}

/// The devices of [`write`]; lines that are none are left out.
pub fn parse(text: &str) -> Vec<Info> {
    let one = |line: &str| {
        let mut p = line.splitn(5, '\t');
        let mut number = || p.next()?.parse::<u8>().ok();
        let kind = match number()? {
            0 => Kind::Mouse,
            1 => Kind::Keyboard,
            2 => Kind::Headset,
            3 => Kind::Controller,
            5 => Kind::Battery,
            _ => Kind::Other,
        };
        let percent = number()?.min(100);
        let (roughly, charging) = (number()? == 1, number()? == 1);
        Some(Info {
            name: p.next()?.to_string(),
            kind,
            battery: Some(Battery {
                percent,
                roughly,
                charging,
            }),
            ..Default::default()
        })
    };
    text.lines().filter_map(one).collect()
}

/// When to say that a battery is getting empty, percent.
pub const LOW: u8 = 15;
pub const EMPTY: u8 = 5;

/// Who was told of already, and at which of the two.
#[derive(Default, Debug)]
pub struct Warned(Vec<(String, u8)>);

impl Warned {
    /// The devices to warn of now, each once at each step on its way down (pure; unit tested).
    pub fn news(&mut self, now: &[Info]) -> Vec<Info> {
        let mut out = Vec::new();
        for i in now {
            let Some(b) = i.battery else { continue };
            let step = match b.percent {
                _ if b.charging => None,
                p if p <= EMPTY => Some(EMPTY),
                p if p <= LOW => Some(LOW),
                _ => None,
            };
            let told = self.0.iter().position(|w| w.0 == i.name);
            match (told, step) {
                // A little more again, as batteries say after a rest, is no reason to say it
                // twice.
                (Some(at), None) if b.charging || b.percent > LOW + 5 => {
                    self.0.remove(at);
                }
                (Some(at), Some(step)) if step < self.0[at].1 => {
                    self.0[at].1 = step;
                    out.push(i.clone());
                }
                (None, Some(step)) => {
                    self.0.push((i.name.clone(), step));
                    out.push(i.clone());
                }
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(percent: u8, charging: bool) -> Vec<Info> {
        vec![Info {
            name: "Mouse".into(),
            kind: Kind::Mouse,
            battery: Some(Battery {
                percent,
                roughly: false,
                charging,
            }),
            ..Default::default()
        }]
    }

    #[test]
    fn lines_come_back() {
        let mut all = at(82, true);
        all.push(Info {
            name: "A\tb".into(),
            kind: Kind::Headset,
            battery: Some(Battery {
                percent: 5,
                roughly: true,
                charging: false,
            }),
            ..Default::default()
        });
        all.push(Info::default()); // no battery
        let back = parse(&write(&all));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0], all[0]);
        assert_eq!(
            (back[1].name.as_str(), back[1].kind),
            ("A b", Kind::Headset)
        );
        assert_eq!(back[1].battery, all[1].battery);
        assert!(parse("x\n1\t2\n").is_empty());
    }

    #[test]
    fn warns_once_at_each_step() {
        let mut w = Warned::default();
        let mut say = |p, c| w.news(&at(p, c)).len();
        assert_eq!(say(40, false), 0);
        assert_eq!(say(15, false), 1);
        assert_eq!(say(14, false), 0);
        assert_eq!(say(16, false), 0);
        assert_eq!(say(15, false), 0);
        assert_eq!(say(5, false), 1);
        assert_eq!(say(8, false), 0);
        assert_eq!(say(4, false), 0);
        assert_eq!(say(10, true), 0);
        assert_eq!(say(10, false), 1); // after it was charged a little
        assert_eq!(say(100, false), 0);
        assert_eq!(say(3, false), 1);
    }
}
