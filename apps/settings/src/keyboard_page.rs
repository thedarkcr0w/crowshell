//! Settings > Mouse & keyboard > your keyboard: an MCHOSE Mix 87 III key by key
//! (`crow_peripherals::mchose`). On top its keys are drawn, to click or to sweep over; below
//! are the rows of one of four tabs: how the keys press (depth, rapid trigger, dead zones),
//! what they do, their lights, and the keyboard as a whole.
//!
//! What is shown is what was read from the keyboard, plus what the user just changed, which a
//! worker writes: each change as it is made, one after the other.

use std::collections::BTreeSet;

use crow_peripherals::mchose::keys::{Action, Place, SIZE, groups, tenkeyless};
use crow_peripherals::mchose::settings::{
    EFFECTS, Effect, LEAST_DEPTH, LOGO_EFFECTS, Light, MOST_DEAD, Micron, OWN_COLORS, Part, RATES,
    SNAPS, SWITCHES, Settings, Snap, Special, Travel, WHENS,
};
use crow_peripherals::mchose::{Keyboard, is_ours, keyboard::version, usual};
use crow_render::{Align, Canvas, Color, Rect, Renderer, TextStyle};
use crow_theme::window::{CARD, CARD_HOVER, SELECTED};
use crow_theme::{ACCENT, FAINT, FONT, FONT_ICONS, MUTED, TEXT};
use crow_ui::stops;
use crow_win32::Win;

use crate::page::{
    Armed, Button, Form, Group, ListPage, Note, Page, Row, Slider, Source, Stop, Typed, Worker,
    button, choice, primary, spot,
};

// --- What can be clicked -----------------------------------------------------------------------

const S_DEPTH: usize = 1;
const S_PRESS: usize = 2;
const S_RELEASE: usize = 3;
const S_TOP: usize = 4;
const S_BOTTOM: usize = 5;
const S_CALM: usize = 6;
const S_BRIGHT: usize = 7;
const S_SPEED: usize = 8;
const S_LOGO_BRIGHT: usize = 9;
const S_LOGO_SPEED: usize = 10;
const S_HOLD: usize = 11;
const S_SHALLOW: usize = 12;
const S_DEEP: usize = 13;

const RAPID: usize = 20;
const LASTING: usize = 21;
const FINE: usize = 22;
const STABLE: usize = 23;
const CALIBRATE: usize = 24;
const DEBOUNCE: usize = 25;
const WIN_LOCK: usize = 26;
const RAINBOW: usize = 27;
const LOGO_RAINBOW: usize = 28;

const KEY_SWITCH: usize = 30; // and the next ones, as in the other lists
const RATE: usize = 40;
const RESET: usize = 60;
const AGAIN: usize = 61;
const AT_FIRST: usize = 64;
const KIND: usize = 70;
const SNAP: usize = 80;
const SUGGESTED: usize = 88;
const SLOT: usize = 90;
const WHEN: usize = 100;
const WHEN_PICK: usize = 110;
const WAY: usize = 125;
const COLOR: usize = 130;
const LOGO_COLOR: usize = 140;
const LOGO_EFFECT: usize = 150;
const TYPED: usize = 160;
const HEX: usize = 161;
const LOGO_HEX: usize = 162;
const GROUP: usize = 170;
/// The chips in the room a list leaves: actions, or effects.
const CHIP: usize = 1000;

// On top of the list.
const TOP: usize = 100_000;
const BACK: usize = TOP;
const TAB: usize = TOP + 10;
const PROFILE: usize = TOP + 20;
const ALL: usize = TOP + 30;
const WASD: usize = TOP + 31;
const NONE: usize = TOP + 32;
const ALONE: usize = TOP + 40;
const WITH_FN: usize = TOP + 41;
const KEY: usize = TOP + 1000;

const COLORS: [(u8, u8, u8); 9] = [
    (255, 255, 255),
    (255, 0, 0),
    (255, 90, 0),
    (255, 200, 0),
    (0, 255, 60),
    (0, 200, 255),
    (10, 80, 255),
    (190, 0, 255),
    (0, 0, 0),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Press,
    Does,
    Lights,
    Whole,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Press, "How keys press"),
    (Tab::Does, "What keys do"),
    (Tab::Lights, "Lights"),
    (Tab::Whole, "Keyboard"),
];

const KINDS: [&str; 6] = [
    "One thing",
    "Snap tap",
    "Rappy snappy",
    "Tap or hold",
    "Toggle",
    "Dynamic",
];

fn kind_of(s: &Special) -> Option<usize> {
    Some(match s {
        Special::None => 0,
        Special::SnapTap { .. } => 1,
        Special::Rappy { .. } => 2,
        Special::TapHold { .. } => 3,
        Special::Toggle { .. } => 4,
        Special::Dynamic { .. } => 5,
        Special::Unknown => return None,
    })
}

/// What becomes of a key made special, until the user says otherwise.
fn at_first(kind: usize, was: Action) -> Special {
    match kind {
        3 => Special::TapHold {
            tap: was,
            hold: Action(0x10, 2, 0), // Shift
            ms: 200,
        },
        4 => Special::Toggle { key: was },
        5 => Special::Dynamic {
            shallow: 1000,
            deep: 3000,
            parts: [
                Part {
                    action: was,
                    when: WHENS[FIRST_WHEN[0]].1,
                },
                Part::default(),
                Part::default(),
                Part::default(),
            ],
        },
        _ => Special::None,
    }
}

/// When each of a dynamic key's four does something at first.
const FIRST_WHEN: [usize; 4] = [6, 1, 2, 3];

/// "1.50 mm", "0.105 mm".
fn mm(m: Micron) -> String {
    match m % 10 {
        0 => format!("{:.2} mm", m as f32 / 1000.0),
        _ => format!("{:.3} mm", m as f32 / 1000.0),
    }
}

/// Where `now` is on a slider from `least` to `most`. Squared: short ways, where a little more
/// matters, get more of the slider.
fn along(now: Micron, least: Micron, most: Micron, squared: bool) -> f32 {
    let v = now.saturating_sub(least) as f32 / (most - least).max(1) as f32;
    if squared { v.sqrt() } else { v }
}

fn value_at(v: f32, least: Micron, most: Micron, step: Micron, squared: bool) -> Micron {
    let v = if squared { v * v } else { v };
    let m = least as f32 + v * (most - least) as f32;
    ((m / step as f32).round() as Micron * step).clamp(least, most)
}

/// "#RRGGBB", with or without the sign.
fn hex(t: &str) -> Option<(u8, u8, u8)> {
    let t = t.trim().trim_start_matches('#');
    if t.len() != 6 || !t.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(t, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

fn hex_of(c: (u8, u8, u8)) -> String {
    format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2)
}

/// What a worker comes back with.
enum Came {
    Read(Box<std::result::Result<(Keyboard, Settings), String>>),
    Saved(Box<std::result::Result<Settings, String>>),
}

fn read(path: Option<String>) -> std::result::Result<(Keyboard, Settings), String> {
    let path = match path {
        Some(p) => p,
        None => {
            let devices = crow_win32::hid::devices();
            let ours = devices.into_iter().find(is_ours);
            ours.ok_or("No keyboard that can be set up here is plugged in")?
                .path
        }
    };
    let k = Keyboard::new(path);
    let s = k
        .load()
        .map_err(|e| format!("Can't ask the keyboard: {}", e.message()))?;
    if !s.known() {
        return Err("It says something we don't understand, so it is left alone".into());
    }
    Ok((k, s))
}

// --- The rows ----------------------------------------------------------------------------------

/// A grid of things to choose from, in the room the list leaves.
struct Chips {
    columns: usize,
    /// Label, id, and whether it is the one chosen.
    items: Vec<(String, usize, bool)>,
}

const CHIP_H: f32 = 32.0;
const CHIP_GAP: f32 = 6.0;

impl Chips {
    fn height(&self) -> f32 {
        let rows = self.items.len().div_ceil(self.columns);
        rows as f32 * (CHIP_H + CHIP_GAP)
    }

    fn rects(&self, room: Rect) -> impl Iterator<Item = (&(String, usize, bool), Rect)> {
        let n = self.columns;
        let w = (room.w + CHIP_GAP) / n as f32 - CHIP_GAP;
        self.items.iter().enumerate().map(move |(i, item)| {
            let x = room.x + (i % n) as f32 * (w + CHIP_GAP);
            let y = room.y + (i / n) as f32 * (CHIP_H + CHIP_GAP);
            (item, Rect::new(x, y, w, CHIP_H))
        })
    }
}

struct Keys {
    /// Which keyboard: its HID path, or the first that is found.
    path: Option<String>,
    /// Nothing is read or written: for pictures.
    demo: bool,
    keyboard: Option<Keyboard>,
    places: Vec<Place>,
    /// What the keyboard is set to, what of it was sent to be written, and what is shown.
    on: Option<Settings>,
    sent: Option<Settings>,
    shown: Option<Settings>,
    trouble: Option<String>,
    worker: Worker<Came>,
    tab: Tab,
    /// The keys chosen, as they are in `places`.
    chosen: BTreeSet<usize>,
    with_fn: bool,
    /// Which of a special key's actions is being chosen.
    slot: usize,
    /// The part of a dynamic key whose times are listed.
    open: Option<usize>,
    /// Snap tap or rappy snappy: the key that goes with it is asked for.
    pairing: Option<usize>,
    group: usize,
    form: Form<3>,
    /// A slider that is being dragged.
    sliding: Option<(usize, f32)>,
    armed: Armed,
}

impl Keys {
    fn new(win: Option<Win>, path: Option<String>) -> Self {
        let mut k = Self {
            path,
            demo: false,
            keyboard: None,
            places: tenkeyless(),
            on: None,
            sent: None,
            shown: None,
            trouble: None,
            worker: Worker::new(win),
            tab: Tab::Press,
            chosen: BTreeSet::new(),
            with_fn: false,
            slot: 0,
            open: None,
            pairing: None,
            group: 0,
            form: Form::default(),
            sliding: None,
            armed: Armed::default(),
        };
        k.read();
        k
    }

    fn demo() -> Self {
        let mut k = Self {
            path: None,
            demo: true,
            keyboard: None,
            places: tenkeyless(),
            on: None,
            sent: None,
            shown: None,
            trouble: None,
            worker: Worker::new(None),
            tab: Tab::Press,
            chosen: BTreeSet::new(),
            with_fn: false,
            slot: 0,
            open: None,
            pairing: None,
            group: 0,
            form: Form::default(),
            sliding: None,
            armed: Armed::default(),
        };
        let mut s = Settings::made_up();
        for u in [0x1A, 0x04, 0x16, 0x07] {
            let key = s.key_of(Action::key(u)).unwrap_or(0);
            let mut t = s.travel(key);
            (t.depth, t.rapid, t.press, t.release) = (400, true, 100, 120);
            s.set_travel(key, &t);
        }
        k.on = Some(s.clone());
        k.shown = Some(s);
        k
    }

    fn read(&mut self) {
        let path = self.path.clone();
        self.worker
            .run(move |r| r.send(Came::Read(Box::new(read(path)))));
    }

    /// Changes what is shown, and has it written.
    fn change(
        &mut self,
        f: impl FnOnce(&mut Settings) -> std::result::Result<(), &'static str>,
    ) -> Note {
        let mut new = self.shown.clone()?;
        if let Err(e) = f(&mut new) {
            return Some((e.into(), true));
        }
        self.shown = Some(new);
        self.write();
        None
    }

    /// Writes what is shown but not on the keyboard yet, unless something is being written;
    /// it is then written next.
    fn write(&mut self) {
        let (Some(on), Some(shown), None) = (&self.on, &self.shown, &self.sent) else {
            return;
        };
        if on == shown {
            return;
        }
        if self.demo {
            self.on = self.shown.clone();
            return;
        }
        let Some(k) = self.keyboard.clone() else {
            return;
        };
        let (before, after) = (on.clone(), shown.clone());
        self.sent = Some(after.clone());
        self.worker.then(move |r| {
            let saved = k.save(&before, &after);
            let saved = saved.map_err(|e| e.message().to_string());
            r.send(Came::Saved(Box::new(saved)));
        });
    }

    fn came(&mut self, c: Came) -> Note {
        match c {
            Came::Read(r) => match *r {
                Ok((k, s)) => {
                    self.keyboard = Some(k);
                    self.trouble = None;
                    // Unless the user was faster.
                    if self.sent.is_none() && self.on == self.shown {
                        self.on = Some(s.clone());
                        self.shown = Some(s);
                    }
                    None
                }
                Err(e) => {
                    if self.sent.is_none() {
                        self.on = None;
                        self.shown = None;
                    }
                    self.trouble = Some(e);
                    None
                }
            },
            Came::Saved(r) => {
                let sent = self.sent.take();
                match *r {
                    Ok(s) if self.shown == sent => {
                        self.on = Some(s.clone());
                        self.shown = Some(s);
                        None
                    }
                    Ok(_) => {
                        // More was changed since.
                        self.on = sent;
                        self.write();
                        None
                    }
                    Err(e) => {
                        self.shown = self.on.clone();
                        if !self.demo {
                            let path = self.path.clone();
                            self.worker
                                .then(move |r| r.send(Came::Read(Box::new(read(path)))));
                        }
                        Some((format!("Nothing was changed: {e}"), true))
                    }
                }
            }
        }
    }

    /// Where a drawn key is in the keyboard's areas.
    fn index(&self, place: usize) -> Option<usize> {
        self.shown.as_ref()?.places().get(place)?.1
    }

    /// The chosen keys that have magnets, or all that were chosen.
    fn indexes(&self, magnetic: bool) -> Vec<usize> {
        let chosen = self.chosen.iter();
        chosen
            .filter(|p| !magnetic || !self.places[**p].button)
            .filter_map(|p| self.index(*p))
            .collect()
    }

    /// The one key whose action is set, and its name.
    fn key(&self) -> Option<(usize, String)> {
        let p = *self.chosen.first()?;
        Some((self.index(p)?, self.places[p].factory.name()))
    }

    fn layer(&self) -> usize {
        let s = self.shown.as_ref();
        s.map_or(0, |s| s.layer(self.with_fn))
    }

    fn name_of(&self, index: usize) -> String {
        let s = self.shown.as_ref();
        s.map_or_else(String::new, |s| s.factory_action(0, index).name())
    }

    fn set_travels(&mut self, f: impl Fn(&mut Travel)) -> Note {
        let keys = self.indexes(true);
        self.change(|s| {
            for k in keys {
                let mut t = s.travel(k);
                f(&mut t);
                s.set_travel(k, &t);
            }
            Ok(())
        })
    }

    fn set_lights(&mut self, f: impl FnOnce(&mut Light)) -> Note {
        self.change(|s| {
            let mut l = s.lights();
            f(&mut l);
            s.set_lights(&l);
            Ok(())
        })
    }

    fn set_logo(&mut self, f: impl FnOnce(&mut Light)) -> Note {
        self.change(|s| {
            let mut l = s.logo();
            f(&mut l);
            s.set_logo(&l);
            Ok(())
        })
    }

    /// A slider's value: where it is dragged to, or `now`.
    fn slid(&self, id: usize) -> Option<f32> {
        self.sliding.filter(|s| s.0 == id).map(|s| s.1)
    }

    /// A slider for a way of keys.
    fn way(&self, id: usize, now: Micron, least: Micron, most: Micron, squared: bool) -> Slider {
        let step = self.step(id);
        let shown = match self.slid(id) {
            Some(v) => value_at(v, least, most, step, squared),
            None => now,
        };
        Slider::new(along(shown, least, most, squared), mm(shown), id)
    }

    fn step(&self, id: usize) -> Micron {
        match (id, &self.shown) {
            (S_PRESS | S_RELEASE, Some(s)) => s.rapid_step().0,
            (S_SHALLOW | S_DEEP, _) => 100,
            _ => 10,
        }
    }

    /// The range of a way's slider, and whether it is squared.
    fn range(&self, id: usize) -> (Micron, Micron, bool) {
        let Some(s) = &self.shown else {
            return (0, 1, false);
        };
        // What all of the chosen keys can be set to.
        let keys = self.indexes(true);
        let deepest = keys
            .iter()
            .map(|k| Settings::deepest(s.travel(*k).switch))
            .min()
            .unwrap_or(3400);
        match id {
            S_DEPTH => (LEAST_DEPTH, deepest, false),
            S_PRESS | S_RELEASE => (s.rapid_step().1, deepest, true),
            S_TOP | S_BOTTOM => (0, MOST_DEAD, false),
            S_SHALLOW => (100, deepest - 200, false),
            _ => (200, deepest - 100, false),
        }
    }

    fn press_rows(&self, s: &Settings) -> Vec<Group> {
        let keys = self.indexes(true);
        let mut rows = Vec::new();
        if keys.is_empty() {
            rows.push(Row::new(
                '\u{E765}',
                "Choose keys above",
                "Click them, or sweep over several with the button down",
            ));
        } else {
            rows = self.travel_rows(s, &keys);
        }
        let (step, _) = s.rapid_step();
        let calm = match self.slid(S_CALM) {
            Some(v) => (v * 15.0).round() as u8,
            None => s.calm(),
        };
        let all = vec![
            Row::new(
                '\u{E9D9}',
                "Finer steps of rapid trigger",
                format!(
                    "Thousandths of a millimeter instead of hundredths; now {}",
                    mm(step)
                ),
            )
            .switched(s.fine(), FINE),
            Row::new(
                '\u{E945}',
                "Calm rapid trigger",
                "Further right: steadier, and a little slower",
            )
            .slider(Slider {
                off: calm == 0,
                ..Slider::new(
                    f32::from(calm) / 15.0,
                    match calm {
                        0 => "Off".to_string(),
                        n => n.to_string(),
                    },
                    S_CALM,
                )
            }),
            Row::new(
                '\u{E72E}',
                "Hold still at the bottom",
                "Shaking on a desk doesn't let go of a key that is held down",
            )
            .switched(s.stable(), STABLE),
            Row::new(
                '\u{E823}',
                "Wait for a key to settle",
                "Against letters that come twice; a little slower",
            )
            .switched(s.debounce(), DEBOUNCE),
            Row::new(
                '\u{E9F5}',
                "Adjust while typing",
                "The keyboard measures its keys while they are used",
            )
            .switched(s.calibrates(), CALIBRATE),
        ];
        vec![Group::new("", rows), Group::new("All keys", all)]
    }

    fn travel_rows(&self, s: &Settings, keys: &[usize]) -> Vec<Row> {
        let all: Vec<Travel> = keys.iter().map(|k| s.travel(*k)).collect();
        let most = |f: fn(&Travel) -> Micron| usual(all.iter().map(f)).unwrap_or(0);
        // A row for one of the ways, which says when the keys differ.
        let row = |glyph, title: &str, sub: &str, id, f: fn(&Travel) -> Micron| {
            let now = most(f);
            let differ = all.iter().any(|t| f(t) != now);
            let sub = match differ {
                true => "The chosen keys differ",
                false => sub,
            };
            let (least, longest, squared) = self.range(id);
            let slider = self.way(id, now.clamp(least, longest), least, longest, squared);
            Row::new(glyph, title, sub).slider(slider)
        };
        let rapid = all.iter().all(|t| t.rapid);
        let mut rows = vec![
            row(
                '\u{E74B}',
                "Pressed this far down",
                "How far a key goes before it counts",
                S_DEPTH,
                |t| t.depth,
            ),
            Row::new(
                '\u{E945}',
                "Rapid trigger",
                match rapid || all.iter().all(|t| !t.rapid) {
                    true => "Let go as soon as a key moves up, pressed as soon as it moves down",
                    false => "The chosen keys differ",
                },
            )
            .switched(rapid, RAPID),
        ];
        if rapid {
            rows.extend([
                row(
                    '\u{E74B}',
                    "Pressed again after",
                    "How far down it has to move",
                    S_PRESS,
                    |t| t.press,
                ),
                row(
                    '\u{E74A}',
                    "Let go after",
                    "How far up it has to move",
                    S_RELEASE,
                    |t| t.release,
                ),
                Row::new(
                    '\u{E895}',
                    "Rapid all the way up",
                    "Until a key is let go of completely, not only below the point above",
                )
                .switched(all.iter().all(|t| t.lasting), LASTING),
            ]);
        }
        rows.extend([
            row(
                '\u{E74A}',
                "Dead zone at the top",
                "Resting a finger there does nothing",
                S_TOP,
                |t| t.top,
            ),
            row(
                '\u{E74B}',
                "Dead zone at the bottom",
                "Shaking down there doesn't let go of the key",
                S_BOTTOM,
                |t| t.bottom,
            ),
        ]);
        let kind = usual(all.iter().map(|t| t.switch)).unwrap_or(0);
        let buttons = SWITCHES.iter().enumerate();
        rows.push(
            Row::new('\u{E950}', "Switches", "That are under these keys").with(
                buttons
                    .map(|(i, n)| choice(*n, i == usize::from(kind), KEY_SWITCH + i))
                    .collect(),
            ),
        );
        rows
    }

    fn does_rows(&self, s: &Settings) -> Vec<Group> {
        let (layer, Some((key, name))) = (self.layer(), self.key()) else {
            let hint = "Click one to choose what it does";
            return vec![Group::new(
                "",
                vec![Row::new('\u{E765}', "Choose a key above", hint)],
            )];
        };
        let special = s.special(layer, key);
        let does = match &special {
            Special::SnapTap { other, .. } => format!("Snap tap with {}", self.name_of(*other)),
            Special::Rappy { other } => format!("Rappy snappy with {}", self.name_of(*other)),
            Special::None => s.action(layer, key).name(),
            _ => s.action(layer, key).name(),
        };
        let mut title = name.clone();
        if self.with_fn {
            title = format!("Fn+{title}");
        }
        let factory = s.factory_action(layer, key);
        // Two of the buttons above the keys always do what they do.
        if matches!(factory, Action(0xF0, 0x34 | 0xFA, _)) {
            let sub = "This button can't be given something else to do";
            return vec![Group::new("", vec![Row::new('\u{E765}', title, sub)])];
        }
        let touched = !s.untouched(layer, key);
        let head = Row::new(
            '\u{E765}',
            title,
            match touched {
                true => format!("{does} \u{2014} at first {}", factory.name()),
                false => does,
            },
        )
        .with(match touched {
            true => vec![button("As it was at first", AT_FIRST)],
            false => Vec::new(),
        });
        let mut rows = vec![head];
        // Only keys with magnets know how far down they are.
        let now = match self.pairing {
            Some(k) => Some(k),
            None => kind_of(&special),
        };
        if self.chosen.first().is_some_and(|p| !self.places[*p].button) {
            rows.push(
                Row::new('\u{E943}', "Kind", kind_says(now)).with(
                    KINDS
                        .iter()
                        .enumerate()
                        .map(|(i, n)| choice(*n, now == Some(i), KIND + i))
                        .collect(),
                ),
            );
        }
        if self.pairing.is_some() {
            let mut row = Row::new(
                '\u{E71B}',
                "Which key goes with it?",
                "Click it on the keyboard above",
            );
            if let Some(p) = partner(factory) {
                row = row.with(vec![primary(p.name(), SUGGESTED)]);
            }
            rows.push(row);
            return vec![Group::new("", rows)];
        }
        let slot = |i: usize, title: &str, sub: &str, a: Action| {
            Row::new('\u{E765}', title, sub).with(vec![choice(a.name(), self.slot == i, SLOT + i)])
        };
        let mut picking = true;
        match &special {
            Special::None => {}
            Special::SnapTap { other, counts } => {
                picking = false;
                rows.push(
                    Row::new(
                        '\u{E71B}',
                        "When both are down, this one counts",
                        format!("With {}", self.name_of(*other)),
                    )
                    .with(
                        SNAPS
                            .iter()
                            .enumerate()
                            .map(|(i, (snap, n))| choice(*n, snap == counts, SNAP + i))
                            .collect(),
                    ),
                );
            }
            Special::Rappy { .. } | Special::Unknown => picking = false,
            Special::TapHold { tap, hold, ms } => {
                let shown = match self.slid(S_HOLD) {
                    Some(v) => (v * 100.0).round() as u32 * 10,
                    None => *ms,
                };
                rows.extend([
                    slot(0, "Tapped", "Choose below what it does", *tap),
                    slot(1, "Held", "Choose below what it does", *hold),
                    Row::new('\u{E823}', "Held is longer than", "").slider(Slider::new(
                        shown as f32 / 1000.0,
                        format!("{shown} ms"),
                        S_HOLD,
                    )),
                ]);
            }
            Special::Toggle { key } => {
                rows.push(slot(0, "Stays down", "Until it is pressed again", *key));
            }
            Special::Dynamic {
                shallow,
                deep,
                parts,
            } => {
                for (id, title, now) in [
                    (S_SHALLOW, "The 1st point", *shallow),
                    (S_DEEP, "The 2nd point", *deep),
                ] {
                    let (least, most, squared) = self.range(id);
                    let slider = self.way(id, now.clamp(least, most), least, most, squared);
                    rows.push(Row::new('\u{E74B}', title, "").slider(slider));
                }
                for (i, p) in parts.iter().enumerate() {
                    let when = WHENS.iter().find(|w| w.1 == p.when);
                    let says = match (p.action.plain(), when) {
                        (false, _) => "Nothing",
                        (_, Some(w)) => w.0,
                        _ => "At times that were set in M HUB",
                    };
                    let mut row = slot(i, ["First", "Second", "Third", "Fourth"][i], says, {
                        p.action
                    });
                    if p.action.plain() {
                        row.buttons
                            .push(choice("When", self.open == Some(i), WHEN + i));
                    }
                    rows.push(row);
                    if self.open == Some(i) && p.action.plain() {
                        let picks = WHENS.iter().enumerate();
                        rows.extend(
                            picks.map(|(n, w)| Row::pick(w.0, w.1 == p.when, WHEN_PICK + n)),
                        );
                    }
                }
            }
        }
        let mut out = vec![Group::new("", rows)];
        if picking {
            let of_special = !matches!(special, Special::None);
            let groups = groups();
            let buttons = groups.iter().enumerate();
            out.push(Group::new(
                "Choose what it does",
                vec![
                    Row::new(
                        '\u{E8FD}',
                        "What",
                        match of_special {
                            true => "Keys, and the mouse's buttons",
                            false => "Or type it: Ctrl+C, volume up",
                        },
                    )
                    .with(
                        buttons
                            .map(|(i, (n, _))| choice(*n, self.group == i, GROUP + i))
                            .collect(),
                    ),
                    Row::new('\u{E765}', "Type it", "A key or a combination, then Enter")
                        .field(self.form.field(0, "Ctrl+Shift+Esc", TYPED, 220.0)),
                    Row::room(self.chips().map_or(1.0, |c| c.height())),
                ],
            ));
        }
        out
    }

    fn light_rows(&self, s: &Settings) -> Vec<Group> {
        let l = s.lights();
        let effects = Group::new(
            "Effect of the keys",
            vec![Row::room(self.chips().map_or(1.0, |c| c.height()))],
        );
        let mut rows = Vec::new();
        let now = EFFECTS.iter().find(|e| e.number == l.effect);
        if l.effect == OWN_COLORS {
            let keys = self.indexes(false);
            let color = usual(keys.iter().map(|k| s.color(*k)));
            let mut row = Row::new(
                '\u{E790}',
                "Color of the chosen keys",
                match keys.is_empty() {
                    true => "Choose keys above first",
                    false => "Black is off",
                },
            );
            if !keys.is_empty() {
                row = row.with(spots(color, COLOR)).field(self.form.field(
                    1,
                    &color.map_or_else(String::new, hex_of),
                    HEX,
                    96.0,
                ));
            }
            rows.push(row);
        }
        rows.extend(self.sliders(&l, now, (S_BRIGHT, S_SPEED), (RAINBOW, COLOR, 1)));
        if let Some(ways) = now.and_then(|e| e.ways) {
            let ways = ways.iter().enumerate();
            rows.push(
                Row::new('\u{E8AB}', "Direction", "").with(
                    ways.map(|(i, w)| choice(*w, usize::from(l.other_way) == i, WAY + i))
                        .collect(),
                ),
            );
        }
        let logo = s.logo();
        let chosen = LOGO_EFFECTS.iter().find(|e| e.number == logo.effect);
        let effects_of_logo = LOGO_EFFECTS.iter().enumerate();
        let mut logos = vec![
            Row::new('\u{E734}', "Logo", "The light of its own").with(
                effects_of_logo
                    .map(|(i, e)| choice(e.name, e.number == logo.effect, LOGO_EFFECT + i))
                    .collect(),
            ),
        ];
        if chosen.is_some_and(|e| e.name != "Off") {
            let ids = (S_LOGO_BRIGHT, S_LOGO_SPEED);
            logos.extend(self.sliders(&logo, chosen, ids, (LOGO_RAINBOW, LOGO_COLOR, 2)));
        }
        vec![effects, Group::new("", rows), Group::new("Logo", logos)]
    }

    /// Brightness, speed and color of a light; `color`: the ids of its switch and spots, and
    /// its field.
    fn sliders(
        &self,
        l: &Light,
        effect: Option<&Effect>,
        (bright, speed): (usize, usize),
        (rainbow, color, field): (usize, usize, usize),
    ) -> Vec<Row> {
        let b = match self.slid(bright) {
            Some(v) => (v * 100.0).round() as u8,
            None => l.brightness,
        };
        let mut rows = vec![Row::new('\u{E706}', "Brightness", "").slider(Slider::new(
            f32::from(b) / 100.0,
            format!("{b} %"),
            bright,
        ))];
        if effect.is_some_and(|e| e.speed) {
            let v = match self.slid(speed) {
                Some(v) => (v * 4.0).round() as u8,
                None => l.speed,
            };
            rows.push(Row::new('\u{EC4A}', "Speed", "").slider(Slider::new(
                f32::from(v) / 4.0,
                (v + 1).to_string(),
                speed,
            )));
        }
        if effect.is_some_and(|e| e.color) {
            let mut row = Row::new('\u{E790}', "All colors", "Or one of your own");
            row = row.switched(l.rainbow, rainbow);
            if !l.rainbow {
                let id = [TYPED, HEX, LOGO_HEX][field];
                let now = hex_of(l.color);
                row = row
                    .with(spots(Some(l.color), color))
                    .field(self.form.field(field, &now, id, 96.0));
            }
            rows.push(row);
        }
        rows
    }

    fn whole_rows(&self, s: &Settings) -> Vec<Group> {
        let rates = RATES.iter().enumerate();
        let rows = vec![
            Row::new(
                '\u{EC4A}',
                "Polling rate",
                "How often it tells the PC. It connects anew when this changes",
            )
            .with(
                rates
                    .map(|(i, (hz, _))| choice(format!("{hz} Hz"), s.rate() == Some(i), RATE + i))
                    .collect(),
            ),
            Row::new(
                '\u{E72E}',
                "Turn off the Windows key",
                "So that a game isn't left by mistake. Fn+Windows does it too",
            )
            .switched(s.win_lock(), WIN_LOCK),
        ];
        let about = vec![
            Row::new('\u{E765}', "MCHOSE Mix 87 III", "Connected by cable").with(Vec::new()),
            Row::new('\u{E950}', "Firmware", version(s.firmware)),
            Row::new(
                '\u{E777}',
                "Factory settings",
                "Undoes everything in this profile: keys, lights, all of it",
            )
            .with(vec![self.armed.button("Reset", RESET)]),
        ];
        vec![Group::new("", rows), Group::new("About it", about)]
    }

    /// What is in the list's room.
    fn chips(&self) -> Option<Chips> {
        let s = self.shown.as_ref()?;
        match self.tab {
            Tab::Lights => {
                let now = s.lights().effect;
                let items = EFFECTS.iter().enumerate();
                Some(Chips {
                    columns: 5,
                    items: items
                        .map(|(i, e)| (e.name.to_string(), CHIP + i, e.number == now))
                        .collect(),
                })
            }
            Tab::Does => {
                let (key, _) = self.key()?;
                let layer = self.layer();
                let special = s.special(layer, key);
                let now = match &special {
                    Special::None => s.action(layer, key),
                    Special::Toggle { key } => *key,
                    Special::TapHold { tap, hold, .. } => [*tap, *hold][self.slot.min(1)],
                    Special::Dynamic { parts, .. } => parts[self.slot.min(3)].action,
                    _ => return None,
                };
                let plain = special != Special::None;
                let group = groups().swap_remove(self.group);
                let items = group.1.into_iter().enumerate();
                Some(Chips {
                    columns: if self.group == 0 { 9 } else { 6 },
                    items: items
                        .filter(|(_, a)| !plain || a.plain())
                        .map(|(i, a)| (a.name(), CHIP + i, a == now))
                        .collect(),
                })
            }
            _ => None,
        }
    }

    /// Gives the chosen key something to do.
    fn act(&mut self, a: Action) -> Note {
        let (layer, slot) = (self.layer(), self.slot);
        let (key, _) = self.key()?;
        self.change(|s| {
            let mut special = s.special(layer, key);
            if special != Special::None && !a.plain() {
                return Err("Only keys and the mouse's buttons go here");
            }
            match &mut special {
                Special::None => {
                    s.set_action(layer, key, a);
                    return Ok(());
                }
                Special::TapHold { tap, hold, .. } => *[tap, hold][slot.min(1)] = a,
                Special::Toggle { key } => *key = a,
                Special::Dynamic { parts, .. } => {
                    let p = &mut parts[slot.min(3)];
                    p.action = a;
                    if p.when == 0 {
                        p.when = WHENS[FIRST_WHEN[slot.min(3)]].1;
                    }
                }
                _ => return Ok(()),
            }
            s.set_special(layer, key, &special)
        })
    }

    /// Changes the chosen key's special doings.
    fn respecial(&mut self, f: impl FnOnce(&mut Special)) -> Note {
        let layer = self.layer();
        let (key, _) = self.key()?;
        self.change(|s| {
            let mut special = s.special(layer, key);
            f(&mut special);
            s.set_special(layer, key, &special)
        })
    }

    /// The key that goes with the chosen one was clicked.
    fn pair(&mut self, other: usize) -> Note {
        let kind = self.pairing.take()?;
        let layer = self.layer();
        let (key, _) = self.key()?;
        let special = match kind {
            2 => Special::Rappy { other },
            _ => Special::SnapTap {
                other,
                counts: Snap::Last,
            },
        };
        self.change(|s| s.set_special(layer, key, &special))
    }

    fn choose_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.form.focus = None;
        self.pairing = None;
        self.open = None;
        match tab {
            // One key at a time.
            Tab::Does => {
                let first = self.chosen.first().copied();
                self.chosen = first.into_iter().collect();
            }
            Tab::Whole => self.chosen.clear(),
            _ => {}
        }
    }

    fn choose(&mut self, which: impl Fn(&Place) -> bool) {
        let magnetic = self.tab == Tab::Press;
        self.chosen = (0..self.places.len())
            .filter(|i| !(magnetic && self.places[*i].button) && which(&self.places[*i]))
            .collect();
    }

    /// A click on something above the list.
    fn click_top(&mut self, id: usize, win: Win) -> Note {
        match id {
            BACK => crate::go(win, crate::SEC_INPUT),
            ALL => self.choose(|_| true),
            NONE => self.chosen.clear(),
            WASD => self.choose(|p| {
                let wasd = [0x1A, 0x04, 0x16, 0x07].map(Action::key);
                wasd.contains(&p.factory)
            }),
            ALONE | WITH_FN => {
                self.with_fn = id == WITH_FN;
                self.pairing = None;
            }
            n if (TAB..TAB + TABS.len()).contains(&n) => self.choose_tab(TABS[n - TAB].0),
            n if (PROFILE..PROFILE + 4).contains(&n) => {
                return self.change(|s| {
                    s.choose(n - PROFILE);
                    Ok(())
                });
            }
            n if (KEY..KEY + self.places.len()).contains(&n) && self.tab == Tab::Does => {
                let place = n - KEY;
                if self.pairing.is_some()
                    && let Some(i) = self.index(place)
                {
                    return self.pair(i);
                }
                self.chosen = [place].into();
                self.slot = 0;
                self.open = None;
                self.form.clear();
            }
            _ => {}
        }
        None
    }
}

fn kind_says(kind: Option<usize>) -> &'static str {
    match kind {
        Some(0) => "It does one thing",
        Some(1) => "Two keys that are never down together",
        Some(2) => "Of two keys, the one further down counts",
        Some(3) => "Does one thing tapped, another held",
        Some(4) => "Stays down until pressed again",
        Some(5) => "Up to four things, on the way down and up",
        _ => "Set up in M HUB",
    }
}

/// The key one usually pairs with this one in games.
fn partner(a: Action) -> Option<Action> {
    let Action(0x10, 0, u) = a else {
        return None;
    };
    let pairs = [(0x04, 0x07), (0x1A, 0x16), (0x50, 0x4F), (0x52, 0x51)];
    pairs.iter().find_map(|(x, y)| match u {
        u if u == *x => Some(Action::key(*y)),
        u if u == *y => Some(Action::key(*x)),
        _ => None,
    })
}

fn spots(now: Option<(u8, u8, u8)>, id: usize) -> Vec<Button> {
    let all = COLORS.iter().enumerate();
    all.map(|(i, c)| {
        let color = match c {
            (0, 0, 0) => Color::rgba(60, 60, 64, 1.0),
            c => Color::rgba(c.0, c.1, c.2, 1.0),
        };
        spot(color, now == Some(*c), id + i)
    })
    .collect()
}

impl Source for Keys {
    fn refresh(&mut self) {
        if !self.demo {
            self.read();
        }
    }

    fn window(&mut self, win: Win) {
        self.worker.set_window(win);
    }

    fn woke(&mut self) -> Note {
        let mut note = None;
        for c in self.worker.take() {
            note = self.came(c).or(note);
        }
        note
    }

    fn busy(&self) -> bool {
        self.sent.is_some()
    }

    fn groups(&mut self) -> Vec<Group> {
        let Some(s) = &self.shown else {
            let row = match &self.trouble {
                Some(e) => Row::new('\u{E7BA}', "Not now", e.clone())
                    .with(vec![button("Look again", AGAIN)]),
                None => Row::new('\u{E765}', "Asking the keyboard\u{2026}", ""),
            };
            return vec![Group::new("", vec![row])];
        };
        match self.tab {
            Tab::Press => self.press_rows(s),
            Tab::Does => self.does_rows(s),
            Tab::Lights => self.light_rows(s),
            Tab::Whole => self.whole_rows(s),
        }
    }

    fn click(&mut self, id: usize, win: Win) -> Note {
        if id >= TOP {
            return self.click_top(id, win);
        }
        self.form.focus = match id {
            TYPED => Some(0),
            HEX => Some(1),
            LOGO_HEX => Some(2),
            _ => None,
        };
        let all = |t: &Settings, keys: &[usize], f: fn(&Travel) -> bool| {
            keys.iter().all(|k| f(&t.travel(*k)))
        };
        match id {
            AGAIN => {
                self.trouble = None;
                self.read();
            }
            RAPID => {
                let keys = self.indexes(true);
                let on = all(self.shown.as_ref()?, &keys, |t| t.rapid);
                return self.set_travels(|t| t.rapid = !on);
            }
            LASTING => {
                let keys = self.indexes(true);
                let on = all(self.shown.as_ref()?, &keys, |t| t.lasting);
                return self.set_travels(|t| t.lasting = !on);
            }
            FINE | STABLE | CALIBRATE | DEBOUNCE | WIN_LOCK => {
                return self.change(|s| {
                    match id {
                        FINE => s.set_fine(!s.fine()),
                        STABLE => s.set_stable(!s.stable()),
                        CALIBRATE => s.set_calibrates(!s.calibrates()),
                        DEBOUNCE => s.set_debounce(!s.debounce()),
                        _ => s.set_win_lock(!s.win_lock()),
                    }
                    Ok(())
                });
            }
            RAINBOW => return self.set_lights(|l| l.rainbow = !l.rainbow),
            LOGO_RAINBOW => return self.set_logo(|l| l.rainbow = !l.rainbow),
            RESET => {
                if !self.armed.click(RESET, win) {
                    return None;
                }
                if self.sent.is_some() {
                    return Some(("It is being set: try again in a moment".into(), true));
                }
                let k = self.keyboard.clone()?;
                let p = self.on.as_ref()?.profile()?;
                self.sent = self.shown.clone();
                self.worker.then(move |r| {
                    let reset = k.reset(p).map_err(|e| e.message().to_string());
                    r.send(Came::Saved(Box::new(reset)));
                });
            }
            AT_FIRST => {
                let layer = self.layer();
                let (key, _) = self.key()?;
                return self.change(|s| {
                    s.reset_action(layer, key);
                    Ok(())
                });
            }
            SUGGESTED => {
                let (key, _) = self.key()?;
                let s = self.shown.as_ref()?;
                let other = partner(s.factory_action(0, key)).and_then(|a| s.key_of(a))?;
                return self.pair(other);
            }
            n if (KEY_SWITCH..KEY_SWITCH + SWITCHES.len()).contains(&n) => {
                return self.set_travels(|t| t.switch = (n - KEY_SWITCH) as u8);
            }
            n if (RATE..RATE + RATES.len()).contains(&n) => {
                return self.change(|s| {
                    s.set_rate(n - RATE);
                    Ok(())
                });
            }
            n if (KIND..KIND + KINDS.len()).contains(&n) => {
                let (kind, layer) = (n - KIND, self.layer());
                let (key, _) = self.key()?;
                let s = self.shown.as_ref()?;
                if kind_of(&s.special(layer, key)) == Some(kind) {
                    self.pairing = None;
                    return None;
                }
                self.slot = 0;
                self.open = None;
                self.pairing = matches!(kind, 1 | 2).then_some(kind);
                if self.pairing.is_some() {
                    return None;
                }
                let was = s.factory_action(layer, key);
                if kind != 0 && !was.plain() {
                    return Some(("Only keys that type something can do that".into(), true));
                }
                let special = at_first(kind, was);
                return self.change(|s| s.set_special(layer, key, &special));
            }
            n if (SNAP..SNAP + SNAPS.len()).contains(&n) => {
                return self.respecial(|s| {
                    if let Special::SnapTap { counts, .. } = s {
                        *counts = SNAPS[n - SNAP].0;
                    }
                });
            }
            n if (SLOT..SLOT + 4).contains(&n) => self.slot = n - SLOT,
            n if (WHEN..WHEN + 4).contains(&n) => {
                let i = n - WHEN;
                self.slot = i;
                self.open = (self.open != Some(i)).then_some(i);
            }
            n if (WHEN_PICK..WHEN_PICK + WHENS.len()).contains(&n) => {
                let i = self.open.take()?;
                return self.respecial(|s| {
                    if let Special::Dynamic { parts, .. } = s {
                        parts[i].when = WHENS[n - WHEN_PICK].1;
                    }
                });
            }
            WAY => return self.set_lights(|l| l.other_way = false),
            n if n == WAY + 1 => return self.set_lights(|l| l.other_way = true),
            n if (COLOR..COLOR + COLORS.len()).contains(&n) => {
                return self.color(1, COLORS[n - COLOR]);
            }
            n if (LOGO_COLOR..LOGO_COLOR + COLORS.len()).contains(&n) => {
                return self.color(2, COLORS[n - LOGO_COLOR]);
            }
            n if (LOGO_EFFECT..LOGO_EFFECT + LOGO_EFFECTS.len()).contains(&n) => {
                return self.set_logo(|l| l.effect = LOGO_EFFECTS[n - LOGO_EFFECT].number);
            }
            n if (GROUP..GROUP + groups().len()).contains(&n) => self.group = n - GROUP,
            n if n >= CHIP => {
                let i = n - CHIP;
                return match self.tab {
                    Tab::Lights => {
                        let e = EFFECTS.get(i)?;
                        self.set_lights(|l| {
                            l.effect = e.number;
                            if l.brightness == 0 {
                                l.brightness = 100;
                            }
                        })
                    }
                    _ => {
                        let a = *groups().get(self.group)?.1.get(i)?;
                        self.act(a)
                    }
                };
            }
            _ => {}
        }
        None
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        let i = self.form.focus?;
        let t = self.form.typed(c);
        if t != Typed::Done {
            return (t != Typed::Nothing).then_some(None);
        }
        let text = self.form.get(i).to_string();
        let note = match i {
            0 => match Action::parse(&text) {
                Some(a) => self.act(a),
                None => return Some(Some(("No key is called that".into(), true))),
            },
            _ => match hex(&text) {
                Some(c) => self.color(i, c),
                None => return Some(Some(("A color is six digits: #00AAFF".into(), true))),
            },
        };
        self.form.clear();
        Some(note)
    }

    fn pasted(&mut self, text: &str) {
        self.form.pasted(text);
    }

    fn slide(&mut self, id: usize, value: f32, done: bool) -> Note {
        if !done {
            self.sliding = Some((id, value));
            return None;
        }
        self.sliding = None;
        match id {
            S_DEPTH | S_PRESS | S_RELEASE | S_TOP | S_BOTTOM | S_SHALLOW | S_DEEP => {
                let (least, most, squared) = self.range(id);
                let m = value_at(value, least, most, self.step(id), squared);
                match id {
                    S_DEPTH => self.set_travels(|t| t.depth = m),
                    S_PRESS => self.set_travels(|t| t.press = m),
                    S_RELEASE => self.set_travels(|t| t.release = m),
                    S_TOP => self.set_travels(|t| t.top = m),
                    S_BOTTOM => self.set_travels(|t| t.bottom = m),
                    _ => self.respecial(|s| {
                        if let Special::Dynamic { shallow, deep, .. } = s {
                            // They push each other along.
                            if id == S_SHALLOW {
                                (*shallow, *deep) = (m, (*deep).max(m + 100));
                            } else {
                                (*shallow, *deep) = ((*shallow).min(m - 100), m);
                            }
                        }
                    }),
                }
            }
            S_CALM => self.change(|s| {
                s.set_calm((value * 15.0).round() as u8);
                Ok(())
            }),
            S_BRIGHT => self.set_lights(|l| l.brightness = (value * 100.0).round() as u8),
            S_SPEED => self.set_lights(|l| l.speed = (value * 4.0).round() as u8),
            S_LOGO_BRIGHT => self.set_logo(|l| l.brightness = (value * 100.0).round() as u8),
            S_LOGO_SPEED => self.set_logo(|l| l.speed = (value * 4.0).round() as u8),
            S_HOLD => self.respecial(|s| {
                if let Special::TapHold { ms, .. } = s {
                    *ms = (value * 100.0).round() as u32 * 10;
                }
            }),
            _ => None,
        }
    }
}

impl Keys {
    /// A color was chosen: 1 for keys (the chosen ones, or all in an effect), 2 for the logo.
    fn color(&mut self, of: usize, c: (u8, u8, u8)) -> Note {
        let keys = self.indexes(false);
        self.change(|s| {
            let mut l = s.lights();
            if of == 2 {
                l = s.logo();
                l.color = c;
                s.set_logo(&l);
            } else if l.effect == OWN_COLORS {
                for k in keys {
                    s.set_color(k, c);
                }
            } else {
                l.color = c;
                s.set_lights(&l);
            }
            Ok(())
        })
    }
}

// --- The page ----------------------------------------------------------------------------------

const BAR_H: f32 = 32.0;
const GAP: f32 = 8.0;
const PAD: f32 = 14.0;

/// Keys being swept over.
struct Sweep {
    from: (f32, f32),
    to: (f32, f32),
    /// The key it began on.
    key: Option<usize>,
    before: BTreeSet<usize>,
    moved: bool,
}

pub struct KeyboardPage {
    list: ListPage<Keys>,
    label: TextStyle,
    legend: TextStyle,
    small: TextStyle,
    button: TextStyle,
    glyph: TextStyle,
    /// Width of the labels of the buttons above the list.
    measure: Renderer,
    sweep: Option<Sweep>,
}

/// Where what is above the list goes.
struct Layout {
    /// Buttons: id, label, whether it is the one chosen.
    buttons: Vec<(usize, &'static str, bool, Rect)>,
    /// "Profile", before its buttons.
    profile: Option<Rect>,
    card: Rect,
    /// The top left of the keys, and how wide one is.
    keys: (f32, f32, f32),
    /// What is said under the keys.
    says: Rect,
    list: Rect,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl KeyboardPage {
    /// The page of the keyboard with this HID path (an [`crow_peripherals::Info::id`]), or of
    /// the first that is found.
    pub fn new(r: &Renderer, win: Option<Win>, path: Option<String>) -> crow_render::Result<Self> {
        Self::of(r, Keys::new(win, path))
    }

    /// A made-up keyboard on one of its tabs, for pictures.
    pub fn demo(r: &Renderer, tab: &str) -> crow_render::Result<Self> {
        let mut k = Keys::demo();
        let key = |k: &Keys, usage: u8| {
            let mut places = k.places.iter();
            places.position(|p| p.factory == Action::key(usage))
        };
        let d = key(&k, 0x07);
        let special = match tab {
            "snaptap" => Some(1),
            "hold" => Some(3),
            "dynamic" => Some(5),
            _ => None,
        };
        match tab {
            "does" | "snaptap" | "hold" | "dynamic" => k.choose_tab(Tab::Does),
            "lights" | "colors" => k.choose_tab(Tab::Lights),
            "keyboard" => k.choose_tab(Tab::Whole),
            _ => k.choose(|p| matches!(p.factory, Action(0x10, 0, 0x1A | 0x04 | 0x16 | 0x07))),
        }
        match k.tab {
            Tab::Does => k.chosen = d.into_iter().collect(),
            Tab::Lights if tab == "colors" => {
                let _ = k.set_lights(|l| l.effect = OWN_COLORS);
                k.chosen = d.into_iter().collect();
            }
            _ => {}
        }
        match special {
            Some(1) => {
                k.pairing = Some(1);
                let other = key(&k, 0x04).and_then(|p| k.index(p));
                let _ = other.and_then(|o| k.pair(o));
            }
            Some(n) => {
                let s = at_first(n, Action::key(0x07));
                let _ = k.respecial(|x| *x = s);
            }
            None => {}
        }
        Self::of(r, k)
    }

    fn of(r: &Renderer, keys: Keys) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as B};
        Ok(Self {
            list: ListPage::new(r, keys)?,
            label: r.text_style(FONT, 12.0, N, Align::Leading)?,
            legend: r.text_style(FONT, 11.0, B, Align::Center)?,
            small: r.text_style(FONT, 10.0, N, Align::Center)?,
            button: r.text_style(FONT, 12.0, B, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 12.0, N, Align::Center)?,
            measure: r.clone(),
            sweep: None,
        })
    }

    fn lay_out(&self, area: Rect) -> Layout {
        let k = &self.list.source;
        let wide = |t: &str| (self.measure.measure(&utf16(t), &self.button) + 26.0).ceil();
        let mut buttons = Vec::new();
        let mut x = area.x;
        buttons.push((BACK, "", false, Rect::new(x, area.y, 36.0, BAR_H)));
        x += 36.0 + GAP;
        for (i, (tab, name)) in TABS.iter().enumerate() {
            let w = wide(name);
            let at = Rect::new(x, area.y, w, BAR_H);
            buttons.push((TAB + i, *name, k.tab == *tab, at));
            x += w + GAP;
        }
        // The profiles, at the right.
        let mut profile = None;
        if let Some(s) = &k.shown {
            let w = 34.0;
            let n = s.profiles();
            let start = area.right() - n as f32 * (w + 4.0) + 4.0;
            let word = Rect::new(start - 58.0, area.y, 50.0, BAR_H);
            if word.x > x {
                profile = Some(word);
                for i in 0..n {
                    let at = Rect::new(start + i as f32 * (w + 4.0), area.y, w, BAR_H);
                    let name = ["1", "2", "3", "4"][i];
                    buttons.push((PROFILE + i, name, s.chosen() == i, at));
                }
            }
        }
        let y = area.y + BAR_H + 12.0;
        let unit = ((area.w - 2.0 * PAD) / SIZE.0).min(43.0);
        let left = area.x + (area.w - unit * SIZE.0) / 2.0;
        let bottom = y + PAD + unit * SIZE.1 + 6.0;
        let card = Rect::new(area.x, y, area.w, bottom + BAR_H + 10.0 - y);
        // Under the keys: what is chosen, and buttons that choose.
        let mut right = left + unit * SIZE.0;
        let chooses: &[(usize, &'static str, bool)] = match k.tab {
            Tab::Press | Tab::Lights => &[
                (NONE, "None", false),
                (WASD, "WASD", false),
                (ALL, "All keys", false),
            ],
            Tab::Does => &[
                (WITH_FN, "With Fn", k.with_fn),
                (ALONE, "Alone", !k.with_fn),
            ],
            Tab::Whole => &[],
        };
        for (id, name, on) in chooses {
            let w = wide(name);
            let at = Rect::new(right - w, bottom, w, BAR_H - 2.0);
            buttons.push((*id, name, *on, at));
            right -= w + GAP;
        }
        let says = Rect::new(left + 2.0, bottom, (right - left).max(0.0), BAR_H - 2.0);
        let below = match k.tab {
            Tab::Whole => y, // the keys aren't drawn
            _ => card.bottom() + 14.0,
        };
        Layout {
            buttons,
            profile,
            card,
            keys: (left, y + PAD, unit),
            says,
            list: Rect::new(area.x, below, area.w, area.h),
        }
    }

    fn key_rect(l: &Layout, p: &Place) -> Rect {
        let (x, y, u) = l.keys;
        Rect::new(x + p.x * u, y + p.y * u, p.w * u, p.h * u).inset(1.5, 1.5)
    }

    fn key_at(&self, l: &Layout, x: f32, y: f32) -> Option<usize> {
        let k = &self.list.source;
        k.shown.as_ref()?;
        let place = k
            .places
            .iter()
            .position(|p| Self::key_rect(l, p).inset(-1.5, -1.5).contains(x, y))?;
        // The buttons have no magnets.
        let no = k.tab == Tab::Whole || k.tab == Tab::Press && k.places[place].button;
        (!no).then_some(place)
    }

    fn chip_at(&self, list: Rect, x: f32, y: f32) -> Option<usize> {
        let chips = self.list.source.chips()?;
        let room = self.list.room(list)?;
        let mut at = chips.rects(room);
        at.find(|(_, r)| r.contains(x, y))
            .map(|((_, id, _), _)| *id)
    }

    /// The keys that are swept over.
    fn swept(&mut self, area: Rect) {
        let l = self.lay_out(area);
        let Some(s) = &self.sweep else {
            return;
        };
        let ((ax, ay), (bx, by)) = (s.from, s.to);
        let over = Rect::new(ax.min(bx), ay.min(by), (ax - bx).abs(), (ay - by).abs());
        let mut chosen = s.before.clone();
        let k = &self.list.source;
        for (i, p) in k.places.iter().enumerate() {
            let no = k.tab == Tab::Press && p.button;
            if !no && Self::key_rect(&l, p).overlaps(&over) {
                chosen.insert(i);
            }
        }
        self.list.source.chosen = chosen;
        self.list.reload();
    }

    fn says(&self) -> String {
        let k = &self.list.source;
        if k.shown.is_none() {
            return String::new();
        }
        let n = k.chosen.len();
        let name = k
            .chosen
            .first()
            .map_or_else(String::new, |p| k.places[*p].factory.name());
        match (k.tab, n) {
            (Tab::Whole, _) => String::new(),
            (_, 0) => "No key is chosen".into(),
            (_, 1) => name,
            (_, n) => format!("{n} keys are chosen"),
        }
    }

    fn draw_key(&self, c: &mut Canvas<'_>, i: usize, p: &Place, r: Rect, hover: bool) {
        let k = &self.list.source;
        let radius = if p.button { r.h / 2.0 } else { 6.0 };
        let chosen = k.chosen.contains(&i);
        let legend = p.factory.short();
        let Some((s, key)) = k.shown.as_ref().zip(k.index(i)) else {
            c.fill_round_rect(r, radius, CARD);
            c.text(&utf16(&legend), &self.legend, r, FAINT);
            return;
        };
        let l = s.lights();
        // What is written on it, and its color.
        let mut top = (legend, TEXT);
        let mut below = None;
        let mut lit = None;
        match k.tab {
            Tab::Press if p.button => top.1 = FAINT,
            Tab::Press => {
                let t = s.travel(key);
                let text = mm(t.depth).trim_end_matches(" mm").to_string();
                below = Some((
                    text,
                    if chosen {
                        TEXT
                    } else if t.rapid {
                        ACCENT
                    } else {
                        MUTED
                    },
                ));
            }
            Tab::Does => {
                let layer = k.layer();
                let a = s.action(layer, key);
                top.0 = a.short();
                if !s.untouched(layer, key) {
                    below = Some((top.0.clone(), if chosen { TEXT } else { ACCENT }));
                    top = (p.factory.short(), FAINT);
                }
            }
            Tab::Lights if l.effect == OWN_COLORS => lit = Some(s.color(key)),
            Tab::Lights => lit = (!l.rainbow).then_some(l.color),
            Tab::Whole => {}
        }
        c.fill_round_rect(r, radius, if hover { CARD_HOVER } else { CARD });
        if let Some((red, green, blue)) = lit.filter(|c| *c != (0, 0, 0)) {
            let a = 0.25 + 0.75 * f32::from(l.brightness) / 100.0;
            c.fill_round_rect(r, radius, Color::rgba(red, green, blue, a));
            let light = u32::from(red) * 3 + u32::from(green) * 6 + u32::from(blue);
            if light * 10 > 1500 * 10 && a > 0.6 {
                top.1 = Color::rgba(0, 0, 0, 0.85);
            }
        }
        if chosen {
            if lit.is_none() {
                c.fill_round_rect(r, radius, SELECTED);
            }
            let ring = if lit.is_some() { TEXT } else { ACCENT };
            c.stroke_round_rect(r.inset(1.0, 1.0), radius - 1.0, ring, 2.0);
        } else if hover {
            c.stroke_round_rect(r.inset(0.5, 0.5), radius - 0.5, TEXT.with_alpha(0.35), 1.0);
        }
        let inside = r.inset(2.0, 0.0);
        match below {
            Some((text, color)) if r.h > 30.0 => {
                let half = r.h / 2.0;
                let up = Rect::new(inside.x, r.y + 4.0, inside.w, half - 4.0);
                let down = Rect::new(inside.x, r.y + half - 1.0, inside.w, half - 3.0);
                c.text(&utf16(&top.0), &self.legend, up, top.1);
                c.text(&utf16(&text), &self.small, down, color);
            }
            Some((text, color)) => c.text(&utf16(&text), &self.small, inside, color),
            None => {
                let style = if p.button { &self.small } else { &self.legend };
                c.text(&utf16(&top.0), style, inside, top.1);
            }
        }
    }
}

impl Page for KeyboardPage {
    fn window(&mut self, win: Win) {
        self.list.window(win);
    }

    fn refresh(&mut self) {
        self.list.refresh();
    }

    fn woke(&mut self) -> Note {
        self.list.woke()
    }

    fn settle(&mut self) {
        self.list.settle();
    }

    fn busy(&self) -> bool {
        self.list.busy()
    }

    fn height(&self, area: Rect) -> f32 {
        let below = self.lay_out(area).list;
        below.y - area.y + self.list.height(below)
    }

    fn hit(&self, area: Rect, x: f32, y: f32) -> Option<usize> {
        let l = self.lay_out(area);
        if y < l.list.y {
            let button = l.buttons.iter().find(|b| b.3.contains(x, y));
            return button
                .map(|b| b.0)
                .or_else(|| self.key_at(&l, x, y).map(|i| KEY + i));
        }
        self.chip_at(l.list, x, y)
            .or_else(|| self.list.hit(l.list, x, y))
    }

    fn stops(&self, area: Rect) -> Vec<Stop> {
        let l = self.lay_out(area);
        let keys = Rect::new(area.x, area.y, area.w, l.list.y - area.y);
        let mut v = stops::find(keys, |x, y| self.hit(area, x, y));
        if let Some(room) = self.list.room(l.list) {
            v.extend(stops::find(room, |x, y| self.chip_at(l.list, x, y)));
        }
        v.extend(self.list.stops(l.list));
        v
    }

    fn typing(&self) -> Option<usize> {
        self.list.typing()
    }

    fn is_field(&self, hit: usize) -> bool {
        self.list.is_field(hit)
    }

    fn nudge(&mut self, hit: usize, by: f32, area: Rect) -> Option<Note> {
        self.list.nudge(hit, by, area)
    }

    fn click(&mut self, hit: usize, win: Win) -> Note {
        self.list.click(hit, win)
    }

    fn click_away(&mut self) {
        self.list.source.form.focus = None;
        self.list.reload();
    }

    fn typed(&mut self, c: char) -> Option<Note> {
        self.list.typed(c)
    }

    fn pasted(&mut self, text: &str) {
        self.list.pasted(text);
    }

    fn press(&mut self, area: Rect, x: f32, y: f32) -> bool {
        let l = self.lay_out(area);
        let k = &self.list.source;
        if matches!(k.tab, Tab::Press | Tab::Lights)
            && k.shown.is_some()
            && l.card.contains(x, y)
            && y < l.says.y
        {
            let key = self.key_at(&l, x, y);
            self.sweep = Some(Sweep {
                from: (x, y),
                to: (x, y),
                key,
                before: self.list.source.chosen.clone(),
                moved: false,
            });
            return true;
        }
        self.list.press(l.list, x, y)
    }

    fn drag(&mut self, area: Rect, x: f32, y: f32) {
        let Some(s) = &mut self.sweep else {
            let below = self.lay_out(area).list;
            return self.list.drag(below, x, y);
        };
        s.to = (x, y);
        s.moved |= (x - s.from.0).abs() + (y - s.from.1).abs() > 6.0;
        if s.moved {
            self.swept(area);
        }
    }

    fn release(&mut self) -> Note {
        let Some(s) = self.sweep.take() else {
            return self.list.release();
        };
        if !s.moved {
            let chosen = &mut self.list.source.chosen;
            match s.key {
                Some(k) if !chosen.remove(&k) => {
                    chosen.insert(k);
                }
                Some(_) => {}
                None => chosen.clear(),
            }
            self.list.reload();
        }
        None
    }

    fn minimized(&self) {
        self.list.minimized();
    }

    fn draw(&self, c: &mut Canvas<'_>, r: &Renderer, area: Rect, view: Rect, hover: Option<usize>) {
        let l = self.lay_out(area);
        let k = &self.list.source;
        if k.tab != Tab::Whole {
            c.fill_round_rect(l.card, 12.0, Color::rgba(0, 0, 0, 0.18));
            for (i, p) in k.places.iter().enumerate() {
                let at = Self::key_rect(&l, p);
                self.draw_key(c, i, p, at, hover == Some(KEY + i));
            }
        }
        if let Some(s) = self.sweep.as_ref().filter(|s| s.moved) {
            let ((ax, ay), (bx, by)) = (s.from, s.to);
            let over = Rect::new(ax.min(bx), ay.min(by), (ax - bx).abs(), (ay - by).abs());
            c.fill_round_rect(over, 4.0, ACCENT.with_alpha(0.15));
            c.stroke_round_rect(over, 4.0, ACCENT.with_alpha(0.6), 1.0);
        }
        c.text(&utf16(&self.says()), &self.label, l.says, MUTED);
        if let Some(word) = l.profile {
            c.text(&utf16("Profile"), &self.label, word, MUTED);
        }
        for (id, name, on, at) in &l.buttons {
            let fill = match (*on, hover == Some(*id)) {
                (true, _) => SELECTED,
                (_, true) => CARD_HOVER,
                _ => CARD,
            };
            c.fill_round_rect(*at, 8.0, fill);
            match *id {
                BACK => c.text(&utf16("\u{E72B}"), &self.glyph, *at, TEXT),
                _ => c.text(&utf16(name), &self.button, *at, TEXT),
            }
        }
        self.list.draw(c, r, l.list, view, hover);
        if let Some((chips, room)) = k.chips().zip(self.list.room(l.list)) {
            for ((name, id, on), at) in chips.rects(room) {
                if at.bottom() < view.y || at.y > view.bottom() {
                    continue;
                }
                let fill = match (*on, hover == Some(*id)) {
                    (true, _) => SELECTED,
                    (_, true) => CARD_HOVER,
                    _ => CARD,
                };
                c.fill_round_rect(at, 8.0, fill);
                c.text(&utf16(name), &self.button, at.inset(4.0, 0.0), TEXT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(k: &Keys, usage: u8) -> usize {
        let mut places = k.places.iter();
        places
            .position(|p| p.factory == Action::key(usage))
            .unwrap()
    }

    /// A made-up keyboard's worth of rows on every tab, none of which shows the same id twice.
    #[test]
    fn every_id_is_one_thing() {
        let mut k = Keys::demo();
        let w = place(&k, 0x1A);
        let mut seen = 0;
        for tab in [Tab::Press, Tab::Does, Tab::Lights, Tab::Whole] {
            for kind in [0, 3, 4, 5] {
                k.choose_tab(Tab::Does);
                k.chosen = [w].into();
                let _ = k.respecial(|s| *s = at_first(kind, Action::key(0x1A)));
                k.choose_tab(tab);
                k.chosen = [w].into();
                let mut ids: Vec<usize> = k
                    .chips()
                    .map_or_else(Vec::new, |c| c.items.iter().map(|i| i.1).collect());
                for r in k.groups().into_iter().flat_map(|g| g.rows) {
                    ids.extend(r.buttons.iter().map(|b| b.id));
                    ids.extend(r.switch.map(|s| s.1));
                    ids.extend(r.pick.map(|p| p.1));
                    ids.extend(r.field.map(|f| f.id));
                    ids.extend(r.slider.map(|s| s.id));
                }
                let all = ids.len();
                ids.sort_unstable();
                ids.dedup();
                assert_eq!(ids.len(), all, "{tab:?} {kind}");
                seen += all;
            }
        }
        assert!(seen > 100);
    }

    #[test]
    fn sliders_go_there_and_back() {
        for squared in [false, true] {
            for m in [20, 30, 510, 1500, 3400] {
                let v = along(m, 20, 3400, squared);
                assert_eq!(value_at(v, 20, 3400, 10, squared), m);
            }
        }
        assert_eq!(value_at(0.0, 100, 3000, 10, false), 100);
        assert_eq!(value_at(1.0, 100, 3000, 10, false), 3000);
        assert_eq!(mm(1500), "1.50 mm");
        assert_eq!(mm(105), "0.105 mm");
    }

    #[test]
    fn colors_are_read() {
        assert_eq!(hex("#00AAFF"), Some((0, 0xAA, 0xFF)));
        assert_eq!(hex("00aaff"), Some((0, 0xAA, 0xFF)));
        assert_eq!(hex("0af"), None);
        assert_eq!(hex_of((1, 2, 255)), "#0102FF");
    }

    #[test]
    fn slides_change_the_chosen_keys() {
        let mut k = Keys::demo();
        let (w, q) = (place(&k, 0x1A), place(&k, 0x14));
        k.chosen = [w].into();
        let before = k.shown.clone().unwrap();
        assert!(k.slide(S_DEPTH, 0.5, false).is_none());
        assert_eq!(k.shown.as_ref(), Some(&before));
        assert!(k.slide(S_DEPTH, 1.0, true).is_none());
        let s = k.shown.clone().unwrap();
        assert_eq!(s.travel(k.index(w).unwrap()).depth, 3400);
        assert_eq!(s.travel(k.index(q).unwrap()).depth, 1500);
        assert_eq!(k.on, k.shown);
    }

    #[test]
    fn pairs_keys() {
        let mut k = Keys::demo();
        k.choose_tab(Tab::Does);
        let (a, d) = (place(&k, 0x04), place(&k, 0x07));
        k.chosen = [a].into();
        k.pairing = Some(1);
        assert_eq!(partner(Action::key(0x04)), Some(Action::key(0x07)));
        let d = k.index(d).unwrap();
        assert!(k.pair(d).is_none());
        let s = k.shown.as_ref().unwrap();
        let special = s.special(0, k.index(a).unwrap());
        assert!(matches!(special, Special::SnapTap { other, .. } if other == d));
        // And a thing only normal keys do can't be put in a special one.
        let _ = k.respecial(|s| *s = at_first(4, Action::key(0x04)));
        assert!(k.act(Action(0x30, 0xE9, 0)).is_some());
        assert!(k.act(Action::key(0x05)).is_none());
        let s = k.shown.as_ref().unwrap();
        let special = s.special(0, k.index(a).unwrap());
        assert_eq!(
            special,
            Special::Toggle {
                key: Action::key(5)
            }
        );
    }

    #[test]
    fn what_was_read_waits_for_what_was_changed() {
        let mut k = Keys::demo();
        let read = k.on.clone().unwrap();
        k.sent = Some(read.clone());
        let mut other = read.clone();
        other.set_win_lock(true);
        let keyboard = Keyboard::new("x");
        assert!(
            k.came(Came::Read(Box::new(Ok((keyboard, other.clone())))))
                .is_none()
        );
        assert_eq!(k.shown.as_ref(), Some(&read));
        // It was written, as it came back.
        assert!(k.came(Came::Saved(Box::new(Ok(other.clone())))).is_none());
        assert_eq!(
            (k.shown.as_ref(), k.on.as_ref()),
            (Some(&other), Some(&other))
        );
        // It was not: what is shown is what is on the keyboard.
        let mut wanted = other.clone();
        wanted.set_win_lock(false);
        k.shown = Some(wanted.clone());
        k.sent = Some(wanted);
        let note = k.came(Came::Saved(Box::new(Err("no".into()))));
        assert!(note.is_some_and(|n| n.1));
        assert_eq!(k.shown, k.on);
    }
}
