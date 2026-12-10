//! What an MCHOSE magnetic keyboard is set to: the bytes as they were read, and what they mean.
//!
//! Everything is changed in the bytes themselves, so what we don't know stays as it was. What
//! the bytes are is what the maker's web driver does with them (`funcConfig`, `travelKeys`,
//! `userKeys`, `advancedKeys` in its sources).

use super::keys::{Action, NOTHING, Place, tenkeyless};

/// Room for so many keys in every area; the keyboard has fewer.
pub const KEYS: usize = 128;
/// Layers in a profile: Windows, Windows with Fn, Mac, Mac with Fn.
pub const LAYERS: usize = 4;
pub const CONFIG: usize = 64;
/// 3 bytes a key are used of the 512 of a layer.
pub const KEY_AREA: usize = 3 * KEYS;
pub const KEY_STRIDE: usize = 512;
pub const TRAVEL_AREA: usize = 8 * KEYS;
/// Bytes of a dynamic key, a pair and a toggle.
pub const DYNAMIC: usize = 24;
pub const PAIR: usize = 6;
pub const TOGGLE: usize = 3;
/// Dynamic keys, pairs and toggles each: so many.
pub const SPECIALS: usize = 32;
pub const DYNAMIC_AREA: usize = 768;
pub const PAIR_AREA: usize = 256;
pub const TOGGLE_AREA: usize = 128;

/// Polling rates in Hz, and what the keyboard calls them.
pub const RATES: [(u32, u8); 4] = [(1000, 4), (2000, 3), (4000, 2), (8000, 1)];

/// The switches one can tell the keyboard it has, in its numbers' order.
pub const SWITCHES: [&str; 5] = ["MCHOSE's own", "Flash", "KTEK Max", "Apollo", "Taishan GT"];

/// Depths are in thousandths of a millimeter everywhere here.
pub type Micron = u32;

/// The shortest way a key can be set to go before it counts, and the longest dead zone.
pub const LEAST_DEPTH: Micron = 100;
pub const MOST_DEAD: Micron = 500;

/// Effects of the keys' lights: the keyboard's numbers, names, and what there is to set: speed,
/// a color, and the two directions.
pub struct Effect {
    pub number: u8,
    pub name: &'static str,
    pub speed: bool,
    pub color: bool,
    pub ways: Option<[&'static str; 2]>,
}

const fn effect(number: u8, name: &'static str, speed: bool, color: bool) -> Effect {
    Effect {
        number,
        name,
        speed,
        color,
        ways: None,
    }
}

const fn moving(number: u8, name: &'static str, ways: [&'static str; 2]) -> Effect {
    Effect {
        number,
        name,
        speed: true,
        color: true,
        ways: Some(ways),
    }
}

/// Each key's own color.
pub const OWN_COLORS: u8 = 0;

pub const EFFECTS: [Effect; 23] = [
    effect(OWN_COLORS, "Your own colors", false, false),
    effect(3, "Still", false, true),
    effect(4, "Breathing", true, true),
    effect(1, "Rainbow", true, false),
    effect(2, "Gradient", false, true),
    moving(6, "Wave across", ["Left to right", "Right to left"]),
    moving(7, "Wave down", ["Down", "Up"]),
    moving(8, "From the middle", ["Outwards", "Inwards"]),
    moving(10, "Pinwheel", ["Counterclockwise", "Clockwise"]),
    effect(11, "From below", true, true),
    effect(12, "Back and forth", true, true),
    effect(18, "Slanted stream", true, true),
    effect(22, "Triangles", true, true),
    effect(9, "Stars", true, true),
    effect(20, "Sparkles", true, true),
    effect(21, "Fireworks", true, true),
    effect(19, "Rain", true, true),
    effect(5, "Disco", true, false),
    effect(14, "Ripple on a color", true, true),
    effect(13, "Ripple from a key", true, true),
    effect(15, "Trail of keys", true, true),
    effect(16, "Fireworks from a key", true, true),
    effect(17, "Beam from a key", true, true),
];

pub const LOGO_EFFECTS: [Effect; 4] = [
    effect(0, "Rainbow", true, false),
    effect(1, "Breathing", true, true),
    effect(2, "Still", false, true),
    effect(3, "Off", false, false),
];

/// The lights of the keys, or of the logo.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Light {
    pub effect: u8,
    /// 0 to 100.
    pub brightness: u8,
    /// 0 to 4.
    pub speed: u8,
    /// The second of the effect's two directions.
    pub other_way: bool,
    /// All colors instead of `color`.
    pub rainbow: bool,
    pub color: (u8, u8, u8),
}

/// How deep a key goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Travel {
    /// Which of [`SWITCHES`].
    pub switch: u8,
    /// How far down it counts as pressed.
    pub depth: Micron,
    /// Pressed and let go by how far it moves, wherever it is.
    pub rapid: bool,
    /// As `rapid`, until it is all the way up: without passing `depth` again.
    pub lasting: bool,
    /// How far it has to go down again to be pressed, and up to be let go.
    pub press: Micron,
    pub release: Micron,
    /// At the top and the bottom: nothing happens there.
    pub top: Micron,
    pub bottom: Micron,
}

/// Which of two keys counts when both are down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Snap {
    /// The one pressed last.
    Last,
    /// This one, always.
    This,
    /// The other one, always.
    Other,
    /// Neither.
    Neither,
}

pub const SNAPS: [(Snap, &str); 4] = [
    (Snap::Last, "The last one"),
    (Snap::This, "This key"),
    (Snap::Other, "The other key"),
    (Snap::Neither, "Neither"),
];

/// When, on a dynamic key's way down and up, it presses something, and how long it holds it.
/// There are four places: the start of the way down, its end, the start of the way up and its
/// end. The keyboard keeps three bits for how long after each of the first three (1: a tap, 3:
/// until the next place, 7: until the one after it) and one for the last.
pub const WHENS: [(&str, u16); 10] = [
    ("Down to the 1st point", 0b0_000_000_001),
    ("Down to the 2nd point", 0b0_000_001_000),
    ("Up to the 2nd point", 0b0_001_000_000),
    ("Up to the 1st point", 0b1_000_000_000),
    ("Held from the 1st to the 2nd point", 0b0_000_000_011),
    (
        "Held from the 1st point until it starts to go up",
        0b0_000_011_111,
    ),
    ("Held from the 1st point until it is up", 0b0_011_111_111),
    (
        "Held from the 2nd point until it starts to go up",
        0b0_000_011_000,
    ),
    ("Held from the 2nd point until it is up", 0b0_011_111_000),
    (
        "Held from when it starts to go up until it is up",
        0b0_011_000_000,
    ),
];

/// What one key of a [`Special::Dynamic`] does.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Part {
    pub action: Action,
    /// Bits as in [`WHENS`].
    pub when: u16,
}

/// Keys that do more than press something.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Special {
    None,
    /// Two keys that are never down together.
    SnapTap {
        other: usize,
        counts: Snap,
    },
    /// Two keys of which the one that is down further counts.
    Rappy {
        other: usize,
    },
    /// One thing when it is tapped, another while it is held longer than `ms`.
    TapHold {
        tap: Action,
        hold: Action,
        ms: u32,
    },
    /// Stays down until it is pressed again.
    Toggle {
        key: Action,
    },
    /// Up to four things on the way down and up again.
    Dynamic {
        /// The two points.
        shallow: Micron,
        deep: Micron,
        parts: [Part; 4],
    },
    /// Something we can only show.
    Unknown,
}

const DYNAMIC_KEY: u8 = 0x90;
const TOGGLE_KEY: u8 = 0x91;
const TAP_HOLD: u8 = 0x92;
const RAPPY: u8 = 0x93;
const SNAP_TAP: u8 = 0x94;
/// Two keys too, but the web driver doesn't offer it any more.
const LAST_TAP: u8 = 0x95;

/// One of the three lists that special keys have their entries in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum List {
    Dynamic,
    Pairs,
    Toggles,
}

fn list_of(kind: u8) -> Option<List> {
    match kind {
        DYNAMIC_KEY => Some(List::Dynamic),
        TOGGLE_KEY => Some(List::Toggles),
        TAP_HOLD | RAPPY | SNAP_TAP | LAST_TAP => Some(List::Pairs),
        _ => None,
    }
}

fn two(kind: u8) -> bool {
    matches!(kind, RAPPY | SNAP_TAP | LAST_TAP)
}

/// Everything that was read from the keyboard: the profile that is on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Settings {
    /// As the keyboard says it: 0x0122 is 1.22.
    pub firmware: u16,
    pub base: Vec<u8>,
    pub config: Vec<u8>,
    pub travel: Vec<u8>,
    pub keys: [Vec<u8>; LAYERS],
    /// What the keys did when they left the factory.
    pub factory: [Vec<u8>; LAYERS],
    pub colors: Vec<u8>,
    pub dynamic: Vec<u8>,
    pub pairs: Vec<u8>,
    pub toggles: Vec<u8>,
}

/// Why something can't be set, in words.
pub type Refused = &'static str;

const FULL: Refused = "The keyboard has no room for another key like that";

impl Settings {
    /// Whether all of it looks as we know it. If not, it is only shown.
    pub fn known(&self) -> bool {
        self.profile().is_some()
            && self.rate().is_some()
            && self.places().iter().all(|(_, i)| i.is_some())
            && self.places().iter().all(|(p, i)| {
                p.button || i.is_some_and(|i| self.travel[8 * i] & 0x0F < SWITCHES.len() as u8)
            })
    }

    /// The keys as they lie on the keyboard, and where each is in the areas.
    pub fn places(&self) -> Vec<(Place, Option<usize>)> {
        // Fn switches to a layer, and the layers of all profiles are counted through.
        let same = |a: Action, b: Action| match (a, b) {
            (Action(0xF0, 0xFF, n), Action(0xF0, 0xFF, m)) => n % 4 == m % 4,
            _ => a == b,
        };
        let find = |a: Action| (0..KEYS).find(|i| same(self.factory_action(0, *i), a));
        tenkeyless()
            .into_iter()
            .map(|p| (p, find(p.factory)))
            .collect()
    }

    // --- Profiles ---------------------------------------------------------------------------

    /// The order of the profiles: which is first, second and so on.
    fn order(&self) -> Option<&[u8]> {
        let order = self.base.get(2..6)?;
        let mut sorted = order.to_vec();
        sorted.sort_unstable();
        (sorted == [0, 1, 2, 3]).then_some(order)
    }

    /// How many profiles there are.
    pub fn profiles(&self) -> usize {
        usize::from(self.base[1]).clamp(1, 4)
    }

    /// Which of them is on, from 0.
    pub fn chosen(&self) -> usize {
        usize::from(self.base[0])
    }

    /// The profile that is on, as the areas count them.
    pub fn profile(&self) -> Option<usize> {
        let n = *self.order()?.get(self.chosen())?;
        (self.chosen() < self.profiles()).then_some(usize::from(n))
    }

    pub fn choose(&mut self, n: usize) {
        if n < self.profiles() {
            self.base[0] = n as u8;
        }
    }

    // --- The whole keyboard -----------------------------------------------------------------

    /// Which of [`RATES`].
    pub fn rate(&self) -> Option<usize> {
        RATES.iter().position(|(_, n)| *n == self.config[4] & 0x0F)
    }

    pub fn set_rate(&mut self, i: usize) {
        self.config[4] = self.config[4] & 0xF0 | RATES[i].1;
    }

    fn bit(&self, byte: usize, bit: u8) -> bool {
        self.config[byte] & bit != 0
    }

    fn set_bits(&mut self, byte: usize, bits: u8, on: bool) {
        if on {
            self.config[byte] |= bits;
        } else {
            self.config[byte] &= !bits;
        }
    }

    /// The Windows keys do nothing.
    pub fn win_lock(&self) -> bool {
        self.bit(6, 1)
    }

    pub fn set_win_lock(&mut self, on: bool) {
        self.set_bits(6, 1, on);
    }

    /// The layers for a Mac are on.
    pub fn mac(&self) -> bool {
        self.config[1] & 0x0F & 2 != 0
    }

    /// Waits a moment before it believes that a key was pressed.
    pub fn debounce(&self) -> bool {
        self.config[7] & 0xE0 != 0
    }

    pub fn set_debounce(&mut self, on: bool) {
        self.set_bits(7, 0xE0, on);
    }

    /// Keys keep still at the bottom.
    pub fn stable(&self) -> bool {
        self.bit(7, 2)
    }

    pub fn set_stable(&mut self, on: bool) {
        self.set_bits(7, 2, on);
    }

    /// The keyboard measures its keys again while one types.
    pub fn calibrates(&self) -> bool {
        self.bit(7, 4)
    }

    pub fn set_calibrates(&mut self, on: bool) {
        self.set_bits(7, 4, on);
    }

    /// How calm rapid trigger is: 0 is off, 1 the fastest, 15 the calmest.
    pub fn calm(&self) -> u8 {
        self.config[20].min(15)
    }

    pub fn set_calm(&mut self, n: u8) {
        self.config[20] = n.min(15);
    }

    /// Rapid trigger in steps of a thousandth of a millimeter instead of a hundredth.
    pub fn fine(&self) -> bool {
        self.bit(7, 1)
    }

    pub fn set_fine(&mut self, on: bool) {
        if on == self.fine() {
            return;
        }
        let travels: Vec<Travel> = (0..KEYS).map(|i| self.travel(i)).collect();
        self.set_bits(7, 1, on);
        for p in self.places() {
            if let (Place { button: false, .. }, Some(i)) = p {
                self.set_travel(i, &travels[i]);
            }
        }
    }

    // --- Lights -----------------------------------------------------------------------------

    pub fn lights(&self) -> Light {
        self.light_at(8, 12, 14)
    }

    pub fn logo(&self) -> Light {
        self.light_at(24, 27, 29)
    }

    /// The bytes of a light: effect, brightness and speed, then in the keys' case the
    /// direction; whether it has all colors; its own color.
    fn light_at(&self, at: usize, rainbow: usize, color: usize) -> Light {
        let c = &self.config;
        Light {
            effect: c[at],
            brightness: c[at + 1].min(100),
            speed: 4u8.saturating_sub(c[at + 2]),
            other_way: rainbow > at + 3 && c[at + 3] != 0,
            rainbow: c[rainbow] != 0,
            color: (c[color], c[color + 1], c[color + 2]),
        }
    }

    pub fn set_lights(&mut self, l: &Light) {
        self.set_light_at(8, 12, 14, l);
    }

    pub fn set_logo(&mut self, l: &Light) {
        self.set_light_at(24, 27, 29, l);
    }

    fn set_light_at(&mut self, at: usize, rainbow: usize, color: usize, l: &Light) {
        let now = self.light_at(at, rainbow, color);
        let c = &mut self.config;
        c[at] = l.effect;
        c[at + 1] = l.brightness.min(100);
        c[at + 2] = 4 - l.speed.min(4);
        if rainbow > at + 3 && l.other_way != now.other_way {
            c[at + 3] = l.other_way.into();
        }
        if l.rainbow != now.rainbow {
            c[rainbow] = l.rainbow.into();
        }
        if l.color != now.color {
            [c[color], c[color + 1], c[color + 2]] = [l.color.0, l.color.1, l.color.2];
        }
    }

    /// A key's own color.
    pub fn color(&self, key: usize) -> (u8, u8, u8) {
        let c = &self.colors[3 * key..];
        (c[0], c[1], c[2])
    }

    pub fn set_color(&mut self, key: usize, c: (u8, u8, u8)) {
        self.colors[3 * key..3 * key + 3].copy_from_slice(&[c.0, c.1, c.2]);
    }

    // --- How deep keys go -------------------------------------------------------------------

    /// How deep a key with this switch goes.
    pub fn deepest(switch: u8) -> Micron {
        match switch {
            3 => 3000,
            _ => 3400,
        }
    }

    pub fn travel(&self, key: usize) -> Travel {
        let b = &self.travel[8 * key..8 * key + 8];
        let nine = |lo: u8, hi: u8| Micron::from(lo) + 256 * Micron::from(hi & 1) + 1;
        // Steps of a hundredth, a two-hundredth or a thousandth of a millimeter.
        let step = |n: u8| match n & 3 {
            1 => 5,
            2 => 1,
            _ => 10,
        };
        Travel {
            switch: b[0] & 0x0F,
            depth: 10 * nine(b[2], b[3]),
            rapid: b[1] & 0x0F != 0,
            lasting: b[1] & 0x0F == 2,
            press: step(b[3] >> 3) * nine(b[4], b[5]),
            release: step(b[3] >> 1) * nine(b[6], b[7]),
            top: 10 * Micron::from(b[5] >> 1),
            bottom: 10 * Micron::from(b[7] >> 1),
        }
    }

    /// The smallest step of rapid trigger, and the shortest way it can be set to.
    pub fn rapid_step(&self) -> (Micron, Micron) {
        match self.fine() {
            true => (1, 1),
            false => (10, 20),
        }
    }

    /// A way of rapid trigger as the keyboard keeps it: the step (0 to 2) and how many.
    fn steps(&self, way: Micron, deepest: Micron) -> (u8, u32) {
        let way = way.clamp(self.rapid_step().1, deepest);
        // The finest step that is long enough: 500 of one are the most the web driver sets.
        let (step, size) = match self.fine() {
            true if way <= 500 => (2, 1),
            true if way <= 2500 => (1, 5),
            _ => (0, 10),
        };
        (step, ((way + size / 2) / size).clamp(1, 512))
    }

    pub fn set_travel(&mut self, key: usize, t: &Travel) {
        let deepest = Self::deepest(t.switch);
        let depth = t.depth.clamp(LEAST_DEPTH, deepest) / 10 - 1;
        let (press_step, press) = self.steps(t.press, deepest);
        let (release_step, release) = self.steps(t.release, deepest);
        let dead = |m: Micron| (m.min(MOST_DEAD) / 10) as u8;
        let [dl, dh] = (depth as u16).to_le_bytes();
        let [pl, ph] = (press as u16 - 1).to_le_bytes();
        let [rl, rh] = (release as u16 - 1).to_le_bytes();
        let b = &mut self.travel[8 * key..8 * key + 8];
        b[0] = b[0] & 0xF0 | t.switch & 0x0F;
        b[1] = b[1] & 0xF0
            | match (t.rapid, t.lasting) {
                (false, _) => 0,
                (true, false) => 1,
                (true, true) => 2,
            };
        b[2] = dl;
        b[3] = b[3] & 0xE0 | press_step << 3 | release_step << 1 | dh & 1;
        b[4] = pl;
        b[5] = dead(t.top) << 1 | ph & 1;
        b[6] = rl;
        b[7] = dead(t.bottom) << 1 | rh & 1;
    }

    // --- What keys do -----------------------------------------------------------------------

    /// The layer that is used, without or with Fn.
    pub fn layer(&self, with_fn: bool) -> usize {
        2 * usize::from(self.mac()) + usize::from(with_fn)
    }

    pub fn action(&self, layer: usize, key: usize) -> Action {
        Action::of(&self.keys[layer][3 * key..])
    }

    pub fn factory_action(&self, layer: usize, key: usize) -> Action {
        Action::of(&self.factory[layer][3 * key..])
    }

    fn put_action(&mut self, layer: usize, key: usize, a: Action) {
        self.keys[layer][3 * key..3 * key + 3].copy_from_slice(&a.bytes());
    }

    /// Makes a key do something; it stops being special.
    pub fn set_action(&mut self, layer: usize, key: usize, a: Action) {
        self.clear_special(layer, key);
        self.put_action(layer, key, a);
    }

    /// What it did when it left the factory.
    pub fn reset_action(&mut self, layer: usize, key: usize) {
        self.set_action(layer, key, self.factory_action(layer, key));
    }

    /// Whether the key still does that.
    pub fn untouched(&self, layer: usize, key: usize) -> bool {
        self.action(layer, key) == self.factory_action(layer, key)
    }

    fn list(&mut self, l: List) -> (&mut Vec<u8>, usize) {
        match l {
            List::Dynamic => (&mut self.dynamic, DYNAMIC),
            List::Pairs => (&mut self.pairs, PAIR),
            List::Toggles => (&mut self.toggles, TOGGLE),
        }
    }

    /// The entry after the last one that is used. The web driver keeps them without gaps, and
    /// counts on that.
    fn next_entry(&self, l: List) -> usize {
        self.keys
            .iter()
            .flat_map(|layer| layer.as_chunks::<3>().0)
            .filter(|k| list_of(k[0]) == Some(l))
            .map(|k| usize::from(k[1]) + 1)
            .max()
            .unwrap_or(0)
    }

    /// Takes entry `n` out of a list: those after it move up, and the keys that use them say
    /// so.
    fn take_entry(&mut self, l: List, n: usize) {
        let (area, size) = self.list(l);
        let end = SPECIALS * size;
        if (n + 1) * size > end {
            return;
        }
        area.copy_within((n + 1) * size..end, n * size);
        area[end - size..end].fill(0);
        for layer in &mut self.keys {
            for k in layer.as_chunks_mut::<3>().0 {
                if list_of(k[0]) == Some(l) && usize::from(k[1]) > n {
                    k[1] -= 1;
                }
            }
        }
    }

    /// Makes special keys normal again (both of a pair): they do what they did at first.
    pub fn clear_special(&mut self, layer: usize, key: usize) {
        let a = self.action(layer, key);
        let Some(l) = list_of(a.0) else {
            return;
        };
        let mut keys = vec![key];
        let other = usize::from(a.2);
        if two(a.0) && other < KEYS && other != key && self.action(layer, other).0 == a.0 {
            keys.push(other);
        }
        let mut entries: Vec<usize> = keys
            .iter()
            .map(|k| usize::from(self.action(layer, *k).1))
            .collect();
        for k in keys {
            self.put_action(layer, k, self.factory_action(layer, k));
            self.travel[8 * k + 1] &= 0x0F; // which of a pair counts
        }
        // From the last, so that the others are still where they were.
        entries.sort_unstable();
        entries.dedup();
        for n in entries.into_iter().rev() {
            self.take_entry(l, n);
        }
    }

    pub fn special(&self, layer: usize, key: usize) -> Special {
        let Action(kind, n, more) = self.action(layer, key);
        let n = usize::from(n);
        if list_of(kind).is_none() {
            return Special::None;
        }
        if n >= SPECIALS {
            return Special::Unknown;
        }
        let other = usize::from(more);
        match kind {
            SNAP_TAP | RAPPY if other >= KEYS || other == key => Special::Unknown,
            RAPPY => Special::Rappy { other },
            SNAP_TAP => Special::SnapTap {
                other,
                counts: match self.travel[8 * key + 1] >> 4 {
                    0 => Snap::Last,
                    1 => Snap::This,
                    2 => Snap::Other,
                    3 => Snap::Neither,
                    _ => return Special::Unknown,
                },
            },
            TAP_HOLD => {
                let e = &self.pairs[PAIR * n..];
                Special::TapHold {
                    tap: Action::of(e),
                    hold: Action::of(&e[3..]),
                    ms: 10 * u32::from(more),
                }
            }
            TOGGLE_KEY => Special::Toggle {
                key: Action::of(&self.toggles[TOGGLE * n..]),
            },
            DYNAMIC_KEY => {
                let e = &self.dynamic[DYNAMIC * n..DYNAMIC * (n + 1)];
                Special::Dynamic {
                    shallow: 100 * Micron::from(e[0]),
                    deep: 100 * Micron::from(e[1]),
                    parts: std::array::from_fn(|i| {
                        let p = &e[4 + 5 * i..];
                        Part {
                            action: Action::of(p),
                            when: u16::from_le_bytes([p[3], p[4]]),
                        }
                    }),
                }
            }
            _ => Special::Unknown,
        }
    }

    /// Makes a key special, instead of what it and the key it goes with were. `Unknown` can't
    /// be set.
    pub fn set_special(&mut self, layer: usize, key: usize, s: &Special) -> Result<(), Refused> {
        // Tried on a copy: what doesn't work changes nothing.
        let mut new = self.clone();
        new.clear_special(layer, key);
        if let Special::SnapTap { other, .. } | Special::Rappy { other } = s {
            if *other == key || *other >= KEYS {
                return Err("Choose another key to go with it");
            }
            new.clear_special(layer, *other);
        }
        new.add_special(layer, key, s)?;
        *self = new;
        Ok(())
    }

    fn add_special(&mut self, layer: usize, key: usize, s: &Special) -> Result<(), Refused> {
        let add = |me: &mut Self, l: List, entries: &[&[u8]]| {
            let n = me.next_entry(l);
            if n + entries.len() > SPECIALS {
                return Err(FULL);
            }
            let (area, size) = me.list(l);
            for (i, e) in entries.iter().enumerate() {
                let at = (n + i) * size;
                area[at..at + size].fill(0);
                area[at..at + e.len()].copy_from_slice(e);
            }
            Ok(n as u8)
        };
        match s {
            Special::None => {}
            Special::Unknown => return Err("That can't be set here"),
            Special::SnapTap { other, .. } | Special::Rappy { other } => {
                let kind = match s {
                    Special::Rappy { .. } => RAPPY,
                    _ => SNAP_TAP,
                };
                let (a, b) = (
                    self.factory_action(layer, key),
                    self.factory_action(layer, *other),
                );
                if !a.plain() || !b.plain() {
                    return Err("Only keys that type something can go together");
                }
                let pair = [a.bytes(), b.bytes()].concat();
                let back = [b.bytes(), a.bytes()].concat();
                let n = add(self, List::Pairs, &[&pair, &back])?;
                self.put_action(layer, key, Action(kind, n, *other as u8));
                self.put_action(layer, *other, Action(kind, n + 1, key as u8));
                if let Special::SnapTap { counts, .. } = s {
                    let (this, that) = match counts {
                        Snap::Last => (0, 0),
                        Snap::This => (1, 2),
                        Snap::Other => (2, 1),
                        Snap::Neither => (3, 3),
                    };
                    for (k, p) in [(key, this), (*other, that)] {
                        let b = &mut self.travel[8 * k + 1];
                        *b = *b & 0x0F | p << 4;
                    }
                }
            }
            Special::TapHold { tap, hold, ms } => {
                let e = [tap.bytes(), hold.bytes()].concat();
                let n = add(self, List::Pairs, &[&e])?;
                let time = (ms.min(&1000) / 10) as u8;
                self.put_action(layer, key, Action(TAP_HOLD, n, time));
            }
            Special::Toggle { key: what } => {
                let n = add(self, List::Toggles, &[&what.bytes()])?;
                self.put_action(layer, key, Action(TOGGLE_KEY, n, 0));
            }
            Special::Dynamic {
                shallow,
                deep,
                parts,
            } => {
                let most = Self::deepest(self.travel(key).switch) / 100 - 1;
                let deep = (deep / 100).clamp(2, most) as u8;
                let shallow = ((shallow / 100) as u8).clamp(1, deep - 1);
                let mut e = vec![shallow, deep, deep, shallow];
                for p in parts {
                    e.extend(p.action.bytes());
                    e.extend(p.when.to_le_bytes());
                }
                let n = add(self, List::Dynamic, &[&e])?;
                self.put_action(layer, key, Action(DYNAMIC_KEY, n, 0));
            }
        }
        Ok(())
    }

    /// A keyboard that isn't there: for pictures of the page, and for tests.
    pub fn made_up() -> Self {
        let places = tenkeyless();
        let mut factory: [Vec<u8>; LAYERS] = std::array::from_fn(|l| {
            let mut v = vec![0xF0 + l as u8; KEY_AREA];
            for (i, p) in places.iter().enumerate() {
                v[3 * i..3 * i + 3].copy_from_slice(&p.factory.bytes());
            }
            v
        });
        let fn_keys = [
            (0x3E, Action(0xF0, 0x05, 0)),
            (0x43, Action(0x30, 0xE2, 0)),
            (0x44, Action(0x30, 0xEA, 0)),
            (0x45, Action(0x30, 0xE9, 0)),
            (0x1A, Action(0xF0, 0x32, 0)),
        ];
        for (usage, a) in fn_keys {
            let i = places
                .iter()
                .position(|p| p.factory == Action::key(usage))
                .unwrap_or(0);
            factory[1][3 * i..3 * i + 3].copy_from_slice(&a.bytes());
        }
        let mut config = vec![0; CONFIG];
        config[4] = 1;
        config[7] = 6;
        config[8..17].copy_from_slice(&[6, 80, 2, 0, 0, 0, 0x30, 0x80, 0xFF]);
        config[20] = 5;
        config[24..32].copy_from_slice(&[2, 50, 2, 0, 0, 0xFF, 0x60, 0x20]);
        let mut s = Self {
            firmware: 0x0122,
            base: [0, 3, 0, 1, 2, 3].into_iter().chain([0; 50]).collect(),
            config,
            travel: [0xA0, 0x00, 149, 0, 49, 30, 49, 30].repeat(KEYS),
            keys: factory.clone(),
            factory,
            colors: vec![0; KEY_AREA],
            dynamic: vec![0; DYNAMIC_AREA],
            pairs: vec![0; PAIR_AREA],
            toggles: vec![0; TOGGLE_AREA],
        };
        for (i, _) in places.iter().enumerate() {
            let c = (i * 255 / places.len()) as u8;
            s.set_color(i, (40, c, 255 - c));
        }
        s
    }

    /// The key that had this action at first.
    pub fn key_of(&self, a: Action) -> Option<usize> {
        (a != NOTHING).then(|| {
            let found = |(p, i): &(Place, Option<usize>)| (p.factory == a).then_some(*i);
            self.places().iter().find_map(found).flatten()
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &Settings, usage: u8) -> usize {
        s.key_of(Action::key(usage)).unwrap()
    }

    const A: u8 = 0x04;
    const D: u8 = 0x07;

    #[test]
    fn reads_a_keys_travel() {
        let mut s = Settings::made_up();
        // As a real one was set: 1.50 mm, rapid trigger at 0.51 mm, dead zones of 0.15 mm.
        s.travel[8..16].copy_from_slice(&[0xA0, 0x01, 0x95, 0x00, 0x32, 0x1E, 0x32, 0x1E]);
        let t = s.travel(1);
        let expected = Travel {
            switch: 0,
            depth: 1500,
            rapid: true,
            lasting: false,
            press: 510,
            release: 510,
            top: 150,
            bottom: 150,
        };
        assert_eq!(t, expected);
        // And is written as it was.
        let before = s.clone();
        s.set_travel(1, &t);
        assert_eq!(s, before);
        // Nine bits, and other steps: 2.60 mm, 0.005 mm * 301.
        s.travel[8..16].copy_from_slice(&[0xA0, 0x02, 3, 0b0_1010 | 1, 44, 1, 44, 1]);
        let t = s.travel(1);
        assert_eq!((t.depth, t.lasting), (2600, true));
        assert_eq!((t.press, t.release), (1505, 1505));
    }

    #[test]
    fn sets_a_keys_travel() {
        let mut s = Settings::made_up();
        let mut t = s.travel(3);
        (t.depth, t.press, t.release) = (3400, 3000, 0);
        (t.rapid, t.top, t.bottom) = (true, 9999, 0);
        s.travel[8 * 3 + 1] = 0x20; // which of a pair counts stays
        s.travel[8 * 3] = 0xA1;
        t.switch = 1;
        s.set_travel(3, &t);
        let set = s.travel(3);
        assert_eq!((set.depth, set.press, set.release), (3400, 3000, 20));
        assert_eq!((set.top, set.bottom, set.rapid), (500, 0, true));
        assert_eq!(s.travel[8 * 3..8 * 3 + 2], [0xA1, 0x21]);
        // The others were left alone.
        let fresh = Settings::made_up();
        assert_eq!(s.travel[..24], fresh.travel[..24]);
        assert_eq!(s.travel[32..], fresh.travel[32..]);
    }

    #[test]
    fn fine_steps() {
        let mut s = Settings::made_up();
        let mut t = s.travel(0);
        t.press = 7;
        s.set_travel(0, &t);
        assert_eq!(s.travel(0).press, 20);
        s.set_fine(true);
        assert!(s.fine() && s.stable());
        for (way, kept) in [(7, 7), (1, 1), (500, 500), (503, 505), (2600, 2600)] {
            t.press = way;
            s.set_travel(0, &t);
            assert_eq!(s.travel(0).press, kept);
        }
        t.press = 7;
        s.set_travel(0, &t);
        s.set_fine(false);
        assert_eq!(s.travel(0).press, 20);
        // Keys that aren't there are left alone.
        assert_eq!(
            s.travel[8 * 100..8 * 101],
            Settings::made_up().travel[800..808]
        );
    }

    #[test]
    fn profiles() {
        let mut s = Settings::made_up();
        assert_eq!((s.profiles(), s.profile()), (3, Some(0)));
        s.base[..6].copy_from_slice(&[2, 3, 1, 3, 0, 2]);
        assert_eq!(s.profile(), Some(0));
        s.choose(1);
        assert_eq!((s.base[0], s.profile()), (1, Some(3)));
        s.choose(3); // there are three
        assert_eq!(s.chosen(), 1);
        // Fn of the third profile.
        let f = s.key_of(Action(0xF0, 0xFF, 1)).unwrap();
        s.factory[0][3 * f + 2] = 9;
        assert!(s.known() && s.key_of(Action(0xF0, 0xFF, 1)) == Some(f));
        s.base[2] = 3;
        assert_eq!(s.profile(), None);
        assert!(!s.known());
    }

    #[test]
    fn switches_and_lights_keep_the_rest() {
        let mut s = Settings::made_up();
        // As read from a real one.
        s.config[..32].copy_from_slice(&[
            0x50, 0x08, 0xAA, 0xBB, 0x02, 0x01, 0x10, 0x16, 0x00, 0x64, 0x02, 0x00, 0x01, 0x00,
            0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00, 0x32, 0x02, 0x01,
            0x01, 0xFF, 0x00, 0x00,
        ]);
        assert!(s.known());
        assert_eq!(s.rate().map(|i| RATES[i].0), Some(4000));
        assert!(s.stable() && s.calibrates() && !s.fine() && !s.debounce() && !s.win_lock());
        assert!(!s.mac());
        assert_eq!((s.calm(), s.layer(true)), (5, 1));
        let l = s.lights();
        assert_eq!((l.effect, l.brightness, l.speed), (OWN_COLORS, 100, 2));
        assert_eq!((l.rainbow, l.color), (true, (255, 0, 0)));
        assert_eq!(s.logo().brightness, 50);
        let before = s.clone();
        s.set_lights(&l);
        s.set_logo(&s.logo());
        assert_eq!(s, before);
        s.set_rate(3);
        s.set_win_lock(true);
        s.set_debounce(true);
        s.set_stable(false);
        assert_eq!((s.config[4], s.config[6], s.config[7]), (1, 0x11, 0xF4));
        s.set_lights(&Light {
            effect: 7,
            speed: 4,
            other_way: true,
            rainbow: false,
            color: (1, 2, 3),
            ..l
        });
        assert_eq!(s.config[8..17], [7, 100, 0, 1, 0, 0, 1, 2, 3]);
        assert_eq!(s.config[17..], before.config[17..]);
        s.config[1] = 4 * 2 + 2;
        assert!(s.mac());
        assert_eq!(s.layer(false), 2);
    }

    #[test]
    fn snap_tap_and_back() {
        let mut s = Settings::made_up();
        let (a, d) = (key(&s, A), key(&s, D));
        let fresh = s.clone();
        let snap = Special::SnapTap {
            other: d,
            counts: Snap::This,
        };
        s.set_special(0, a, &snap).unwrap();
        assert_eq!(s.action(0, a), Action(148, 0, d as u8));
        assert_eq!(s.action(0, d), Action(148, 1, a as u8));
        assert_eq!(s.pairs[..12], [16, 0, A, 16, 0, D, 16, 0, D, 16, 0, A]);
        assert_eq!(s.special(0, a), snap);
        let back = Special::SnapTap {
            other: a,
            counts: Snap::Other,
        };
        assert_eq!(s.special(0, d), back);
        // Set another way, it doesn't take more room.
        s.set_special(0, d, &Special::Rappy { other: a }).unwrap();
        assert_eq!(s.next_entry(List::Pairs), 2);
        assert_eq!(s.special(0, a), Special::Rappy { other: d });
        s.reset_action(0, a);
        assert_eq!(s, fresh);
        let itself = Special::Rappy { other: a };
        assert!(s.set_special(0, a, &itself).is_err());
        assert_eq!(s, fresh);
    }

    #[test]
    fn entries_move_up() {
        let mut s = Settings::made_up();
        let (a, d, q) = (key(&s, A), key(&s, D), key(&s, 0x14));
        let tap = |u: u8| Special::TapHold {
            tap: Action::key(u),
            hold: Action(0x10, 1, 0),
            ms: 200,
        };
        s.set_special(0, a, &tap(1)).unwrap();
        s.set_special(1, d, &tap(2)).unwrap();
        s.set_special(
            0,
            q,
            &Special::SnapTap {
                other: d,
                counts: Snap::Last,
            },
        )
        .unwrap();
        assert_eq!(s.action(0, q), Action(148, 2, d as u8));
        s.set_action(0, a, Action::key(9));
        assert_eq!(s.action(1, d), Action(146, 0, 20));
        assert_eq!(s.special(1, d), tap(2));
        assert_eq!(s.action(0, q), Action(148, 1, d as u8));
        assert_eq!(s.action(0, d), Action(148, 2, q as u8));
        assert_eq!(s.pairs[6..12], [16, 0, 0x14, 16, 0, D]);
        assert_eq!(s.pairs[18..], [0; 238]);
        // 32 and no more.
        for k in 20..60 {
            let _ = s.set_special(
                2,
                k,
                &Special::Toggle {
                    key: Action::key(A),
                },
            );
        }
        assert_eq!(s.next_entry(List::Toggles), 32);
        assert_eq!(s.special(2, 55), Special::None);
    }

    #[test]
    fn dynamic_keys() {
        let mut s = Settings::made_up();
        let a = key(&s, A);
        let parts = [
            Part {
                action: Action::key(A),
                when: WHENS[6].1,
            },
            Part {
                action: Action(16, 1, 0),
                when: WHENS[3].1,
            },
            Part::default(),
            Part::default(),
        ];
        let d = Special::Dynamic {
            shallow: 1000,
            deep: 3000,
            parts,
        };
        s.set_special(0, a, &d).unwrap();
        assert_eq!(s.special(0, a), d);
        // Held from the start to the end: 7 for the first place, 7 for the second, 3 for the
        // third; the other at the very end: a bit in the second byte.
        assert_eq!(
            s.dynamic[..14],
            [10, 30, 30, 10, 16, 0, A, 0xFF, 0, 16, 1, 0, 0, 2]
        );
        assert_eq!(0b011_111_111, 7 | 7 << 3 | 3 << 6);
        // The points never cross.
        let wild = Special::Dynamic {
            shallow: 9000,
            deep: 9000,
            parts,
        };
        s.set_special(0, a, &wild).unwrap();
        assert_eq!(s.dynamic[..4], [32, 33, 33, 32]);
        s.clear_special(0, a);
        assert_eq!(s, Settings::made_up());
    }
}
