//! A connected MCHOSE keyboard: reading what it is set to, and writing what was changed.
//!
//! Writing is careful: just before, the bytes are read again, only those the user changed are
//! changed in them, and afterwards they are read once more to see that the keyboard kept them.

use std::ops::Range;
use std::time::Duration;

use crow_win32::hidio;

use super::settings::{
    CONFIG, DYNAMIC, DYNAMIC_AREA, KEY_AREA, KEY_STRIDE, LAYERS, PAIR, PAIR_AREA, Settings, TOGGLE,
    TOGGLE_AREA, TRAVEL_AREA,
};
use super::wire::{Get, Link, MOST, Put, Wire, windows};
use crate::{Result, refused};

/// The keyboard we know: MCHOSE Mix 87 III. Vendor and product id.
pub const MIX_87_III: (u16, u16) = (0x3837, 0x300D);

/// Firmware the maker's web driver sets up with the commands we use: from the first one it
/// accepts to the newest when this was written (its device list says 112, 122 and 123). Any
/// other is only shown.
const FIRMWARE: std::ops::RangeInclusive<u16> = 0x0112..=0x0123;

pub fn supported(firmware: u16) -> bool {
    FIRMWARE.contains(&firmware)
}

/// 0x0122 is 1.22.
pub fn version(firmware: u16) -> String {
    format!("{:x}.{:02x}", firmware >> 8, firmware & 0xFF)
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Keyboard {
    path: String,
}

impl Keyboard {
    /// Of a HID device's path.
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }

    fn open(&self) -> Result<Link<hidio::Channel>> {
        hidio::Channel::open(&self.path).map(Link::new)
    }

    /// Its firmware; asked only once, as devices are looked for often.
    pub fn firmware(&self) -> Result<u16> {
        firmware(&mut self.open()?.impatient())
    }

    /// Reads everything.
    pub fn load(&self) -> Result<Settings> {
        load(&mut self.open()?)
    }

    /// Writes what is different between the two, and reads everything again.
    pub fn save(&self, before: &Settings, after: &Settings) -> Result<Settings> {
        let r = self.open().and_then(|mut l| save(&mut l, before, after));
        if after.rate() == before.rate() {
            return r;
        }
        // With another polling rate it connects anew, perhaps before it has answered.
        self.back(|s| s.rate() == after.rate())
            .ok_or_else(|| r.err().unwrap_or_else(not_kept))
    }

    /// Makes the profile that is on what it was when it left the factory. `profile` is the one
    /// the user saw: the Fn keys change it too.
    pub fn reset(&self, profile: usize) -> Result<Settings> {
        let mut l = self.open()?;
        reset(&mut l, profile)?;
        drop(l);
        self.back(|_| true)
            .ok_or_else(|| refused("the keyboard did not come back yet"))
    }

    /// Waits for the keyboard to be there again, as it should be.
    fn back(&self, right: impl Fn(&Settings) -> bool) -> Option<Settings> {
        (0..16).find_map(|_| {
            std::thread::sleep(Duration::from_millis(500));
            self.load().ok().filter(&right)
        })
    }
}

fn not_kept() -> crate::Error {
    refused("the keyboard didn't keep it")
}

fn firmware<W: Wire>(l: &mut Link<W>) -> Result<u16> {
    let b = l.get(Get::Info, 0, MOST)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn reset<W: Wire>(l: &mut Link<W>, profile: usize) -> Result<()> {
    let now = load(l)?;
    if !now.known() || now.profile() != Some(profile) {
        return Err(refused(
            "another profile was chosen on the keyboard; look again",
        ));
    }
    // Once, and without waiting for its answer: it starts anew.
    l.send(Put::Reset, 0, &[profile as u8])
}

fn load<W: Wire>(l: &mut Link<W>) -> Result<Settings> {
    let firmware = firmware(l)?;
    if !supported(firmware) {
        return Err(refused(
            "its firmware is one this version of CrowShell doesn't know",
        ));
    }
    let mut s = Settings {
        firmware,
        base: l.get(Get::Base, 0, MOST)?,
        config: Vec::new(),
        travel: Vec::new(),
        keys: Default::default(),
        factory: Default::default(),
        colors: Vec::new(),
        dynamic: Vec::new(),
        pairs: Vec::new(),
        toggles: Vec::new(),
    };
    let p = s
        .profile()
        .ok_or_else(|| refused("it says something about its profiles we don't understand"))?;
    s.config = l.get(Get::Config, p * CONFIG, CONFIG)?;
    s.travel = l.get(Get::Travel, p * TRAVEL_AREA, TRAVEL_AREA)?;
    for n in 0..LAYERS {
        let at = (p * LAYERS + n) * KEY_STRIDE;
        s.keys[n] = l.get(Get::Keys, at, KEY_AREA)?;
        s.factory[n] = l.get(Get::Factory, at, KEY_AREA)?;
    }
    s.colors = l.get(Get::Colors, p * KEY_STRIDE, KEY_AREA)?;
    s.dynamic = l.get(Get::Dynamic, p * DYNAMIC_AREA, DYNAMIC_AREA)?;
    s.pairs = l.get(Get::Pairs, p * PAIR_AREA, PAIR_AREA)?;
    s.toggles = l.get(Get::Toggles, p * TOGGLE_AREA, TOGGLE_AREA)?;
    Ok(s)
}

fn save<W: Wire>(l: &mut Link<W>, before: &Settings, after: &Settings) -> Result<Settings> {
    if !before.known() || before.profile().is_none() || after.profile().is_none() {
        return Err(refused("what it says isn't what we know"));
    }
    let p = before.profile().unwrap_or(0);
    // The Fn keys change the profile too.
    let now = l.get(Get::Base, 0, MOST)?;
    if now[..6] != before.base[..6] {
        return Err(refused(
            "another profile was chosen on the keyboard; look again",
        ));
    }
    let area = |get, put, start| Area { get, put, start };
    if before.base != after.base {
        area(Get::Base, Put::Base, 0).patch(l, &before.base, &after.base, whole(MOST))?;
        return load(l);
    }
    // In the web driver's order: modes before travel, entries before the keys that use them.
    area(Get::Config, Put::Config, p * CONFIG).patch(
        l,
        &before.config,
        &after.config,
        match before.config == after.config {
            true => Vec::new(),
            false => whole(CONFIG),
        },
    )?;
    let mut parts = |get, put, start, unit, b: &[u8], a: &[u8]| {
        area(get, put, start).patch(l, b, a, windows(b, a, unit))
    };
    let (b, a) = (before, after);
    use {Get as G, Put as P};
    let at = p * DYNAMIC_AREA;
    parts(G::Dynamic, P::Dynamic, at, DYNAMIC, &b.dynamic, &a.dynamic)?;
    let at = p * PAIR_AREA;
    parts(G::Pairs, P::Pairs, at, PAIR, &b.pairs, &a.pairs)?;
    let at = p * TOGGLE_AREA;
    parts(G::Toggles, P::Toggles, at, TOGGLE, &b.toggles, &a.toggles)?;
    for n in 0..LAYERS {
        let at = (p * LAYERS + n) * KEY_STRIDE;
        parts(G::Keys, P::Keys, at, 3, &b.keys[n], &a.keys[n])?;
    }
    let at = p * TRAVEL_AREA;
    parts(G::Travel, P::Travel, at, 8, &b.travel, &a.travel)?;
    let at = p * KEY_STRIDE;
    parts(G::Colors, P::Colors, at, 3, &b.colors, &a.colors)?;
    load(l)
}

/// All of an area, in packets as the web driver sends them: the last one is moved back so that
/// it is full.
fn whole(len: usize) -> Vec<Range<usize>> {
    let size = MOST.min(len);
    (0..len)
        .step_by(size)
        .map(|at| {
            let start = at.min(len - size);
            start..start + size
        })
        .collect()
}

struct Area {
    get: Get,
    put: Put,
    /// Where the profile's part of it begins.
    start: usize,
}

impl Area {
    /// Writes the windows of the area, with what is different between `before` and `after`
    /// changed in what the keyboard has now.
    fn patch<W: Wire>(
        &self,
        l: &mut Link<W>,
        before: &[u8],
        after: &[u8],
        windows: Vec<Range<usize>>,
    ) -> Result<()> {
        let ours = |r: &Range<usize>| {
            let changed: Vec<usize> = r.clone().filter(|&i| before[i] != after[i]).collect();
            changed
        };
        let mut news = Vec::new();
        for r in &windows {
            let mut b = l.get(self.get, self.start + r.start, r.len())?;
            for i in ours(r) {
                b[i - r.start] = after[i];
            }
            news.push(b);
        }
        for (r, b) in windows.iter().zip(&news) {
            l.put(self.put, self.start + r.start, b)?;
        }
        for r in &windows {
            let b = l.get(self.get, self.start + r.start, r.len())?;
            if ours(r).into_iter().any(|i| b[i - r.start] != after[i]) {
                return Err(not_kept());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::super::keys::Action;
    use super::super::settings::Special;
    use super::*;

    /// A keyboard of memory.
    struct Pretend {
        areas: std::collections::HashMap<u8, Vec<u8>>,
        answers: std::collections::VecDeque<Vec<u8>>,
        /// Offsets and lengths of what was written, and to which area.
        written: Vec<(u8, usize, usize)>,
        /// Keeps nothing of what is written.
        stubborn: bool,
    }

    impl Wire for Pretend {
        fn write(&mut self, report: &[u8]) -> Result<()> {
            assert_eq!((report.len(), report[0], report[1]), (65, 0, 0x55));
            let sum = report[5..].iter().fold(0u8, |s, b| s.wrapping_add(*b));
            assert_eq!(report[4], sum);
            let (command, len) = (report[2], report[5] as usize);
            let at = usize::from(u16::from_le_bytes([report[6], report[7]]));
            let get = match command {
                14 => 4,
                6 => 5,
                9 => 8,
                11 => 10,
                161 => 160,
                163 => 162,
                165 => 164,
                167 => 166,
                3 | 4 | 5 | 7 | 8 | 10 | 160 | 162 | 164 | 166 => command,
                238 => {
                    self.written.push((238, report[9].into(), len));
                    return Ok(());
                }
                _ => panic!("command {command}"),
            };
            let area = self.areas.get_mut(&get).unwrap();
            let mut answer = report.to_vec();
            answer[1] = 0xAA;
            if get == command {
                answer[9..9 + len].copy_from_slice(&area[at..at + len]);
            } else {
                self.written.push((get, at, len));
                if !self.stubborn {
                    area[at..at + len].copy_from_slice(&report[9..9 + len]);
                }
            }
            // Something nobody asked for comes first.
            self.answers
                .push_back([vec![0, 0xA0, 1], vec![0; 62]].concat());
            self.answers.push_back(answer);
            Ok(())
        }

        fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>> {
            Ok(self.answers.pop_front())
        }
    }

    /// With the made-up settings in profile 2, and other bytes everywhere else.
    fn pretend() -> Link<Pretend> {
        let s = Settings::made_up();
        let mut areas = std::collections::HashMap::new();
        let mut put = |n: u8, start: usize, b: &[u8]| {
            let a = areas.entry(n).or_insert_with(|| vec![0x77; 0x2000]);
            a[start..start + b.len()].copy_from_slice(b);
        };
        put(3, 0, &[0x22, 0x01]);
        put(4, 0, &[1, 3, 0, 2, 1, 3]);
        put(5, 128, &s.config);
        put(160, 2048, &s.travel);
        for n in 0..4 {
            put(8, (8 + n) * 512, &s.keys[n]);
            put(7, (8 + n) * 512, &s.factory[n]);
        }
        put(10, 1024, &s.colors);
        put(162, 1536, &s.dynamic);
        put(164, 512, &s.pairs);
        put(166, 256, &s.toggles);
        Link::new(Pretend {
            areas,
            answers: Default::default(),
            written: Vec::new(),
            stubborn: false,
        })
    }

    #[test]
    fn reads_the_profile_that_is_on() {
        let mut l = pretend();
        let s = load(&mut l).unwrap();
        let mut expected = Settings::made_up();
        expected.base = s.base.clone();
        assert_eq!(s, expected);
        assert_eq!(s.profile(), Some(2));
        assert!(s.known() && l.0.written.is_empty());
        // A firmware nobody knows.
        l.0.areas.get_mut(&3).unwrap()[1] = 2;
        assert!(load(&mut l).is_err());
        assert_eq!(version(0x0122), "1.22");
    }

    #[test]
    fn resets_only_the_profile_the_user_saw() {
        let mut l = pretend();
        assert!(reset(&mut l, 1).is_err());
        assert!(l.0.written.is_empty());
        reset(&mut l, 2).unwrap();
        assert_eq!(l.0.written, [(238, 2, 1)]);
    }

    #[test]
    fn writes_only_what_changed() {
        let mut l = pretend();
        let before = load(&mut l).unwrap();
        assert_eq!(save(&mut l, &before, &before).unwrap(), before);
        assert!(l.0.written.is_empty());

        // One key's travel: one packet, and it was read back.
        let mut after = before.clone();
        let mut t = after.travel(20);
        t.depth = 400;
        after.set_travel(20, &t);
        // Meanwhile the keyboard's own keys changed another byte there, which stays.
        l.0.areas.get_mut(&160).unwrap()[2048 + 8 * 21] = 0x42;
        let s = save(&mut l, &before, &after).unwrap();
        assert_eq!(l.0.written, [(160, 2048 + 160, 56)]);
        assert_eq!(s.travel(20).depth, 400);
        assert_eq!(s.travel[8 * 21], 0x42);

        // A switch: the whole configuration of the profile, as the web driver writes it.
        l.0.written.clear();
        let before = s.clone();
        let mut after = before.clone();
        after.set_win_lock(true);
        let s = save(&mut l, &before, &after).unwrap();
        assert!(s.win_lock());
        assert_eq!(l.0.written, [(5, 128, 56), (5, 136, 56)]);

        // A special key: its entry first.
        l.0.written.clear();
        let before = s.clone();
        let mut after = before.clone();
        let special = Special::Toggle {
            key: Action::key(4),
        };
        after.set_special(0, 30, &special).unwrap();
        let s = save(&mut l, &before, &after).unwrap();
        assert_eq!(s.special(0, 30), special);
        assert_eq!(l.0.written, [(166, 256, 56), (8, 4096 + 90, 56)]);

        // Another profile: the base, and all is read again.
        l.0.written.clear();
        let before = s.clone();
        let mut after = before.clone();
        after.choose(0);
        l.0.areas.get_mut(&5).unwrap()[4] = 1;
        let s = save(&mut l, &before, &after).unwrap();
        assert_eq!((s.profile(), s.config[0]), (Some(0), 0x77));
        assert_eq!(l.0.written, [(4, 0, 56)]);
        // What was read before is not written into it.
        assert!(save(&mut l, &before, &before).is_err());
        assert_eq!(l.0.written.len(), 1);
    }

    #[test]
    fn says_when_it_was_not_kept() {
        let mut l = pretend();
        let before = load(&mut l).unwrap();
        let mut after = before.clone();
        after.set_color(3, (1, 2, 3));
        l.0.stubborn = true;
        assert!(save(&mut l, &before, &after).is_err());
    }

    #[test]
    fn whole_areas() {
        assert_eq!(whole(64), [0..56, 8..64]);
        assert_eq!(whole(56), [0..56]);
        assert_eq!(whole(112), [0..56, 56..112]);
    }
}
