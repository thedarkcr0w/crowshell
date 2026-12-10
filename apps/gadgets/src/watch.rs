//! The meters: the processor, the graphics card, the memory, the drives, the network, all of
//! it together, temperatures and fans, the busiest programs, batteries, and this PC. Each is a
//! card of the same width, so that they line up, and can be drawn in several styles.
//!
//! What they show comes from [`crate::live`]; what a reading says is made into a [`Page`], and
//! how that looks is up to the style.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};

use crow_peripherals::{Battery, Info};
use crow_render::{Canvas, Color, Rect};
use crow_ui::menu::Entry;
use crow_win32::adapters;

use crate::gadget::{
    Cx, FIRST_ID, Gadget, Grab, Kit, Look, Type, black, bytes_text, card, choice, submenu,
};
use crate::ink::{Back, Hue, Ink};
use crate::live::{self, Card, Disk, Memory, Net, Now, Pc, Program, Turn, Want, bits};
use crate::sources::short;
use crate::store::Opts;

pub const W: f32 = 236.0;
const PAD: f32 = 13.0;
const INNER: f32 = W - 2.0 * PAD;
const RADIUS: f32 = 14.0;
/// What changes from reading to reading is at least this far inside the card.
const EDGE: f32 = 10.0;
/// Readings in a graph.
const ROOM: usize = 60;
const SPARK: usize = 32;

const M_STYLE: usize = FIRST_ID;
const M_HUE: usize = FIRST_ID + 20;
const M_EVERY: usize = FIRST_ID + 40;
const M_SHOW: usize = FIRST_ID + 50;
const M_BACK: usize = FIRST_ID + 70;
const M_SORT: usize = FIRST_ID + 80;
const M_COUNT: usize = FIRST_ID + 90;
const M_PICK: usize = FIRST_ID + 100;

const EVERY: [(u32, &str); 3] = [
    (1000, "Every second"),
    (2000, "Every 2 seconds"),
    (5000, "Every 5 seconds"),
];
const COUNTS: [usize; 4] = [3, 5, 8, 12];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Cpu,
    Gpu,
    Memory,
    Disk,
    Network,
    System,
    Sensors,
    Programs,
    Batteries,
    Pc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Style {
    Graph,
    Rings,
    Dials,
    Bars,
    /// Bars of blocks.
    Blocks,
    Numbers,
    /// Large figures over a thin line.
    Minimal,
}

const STYLES: [(Style, &str, &str); 7] = [
    (Style::Graph, "graph", "Graph"),
    (Style::Rings, "rings", "Rings"),
    (Style::Dials, "dials", "Dials"),
    (Style::Bars, "bars", "Bars"),
    (Style::Blocks, "blocks", "Blocks"),
    (Style::Numbers, "numbers", "Numbers"),
    (Style::Minimal, "minimal", "Minimal"),
];

/// Something that can be shown or not: its name in the settings file and in the menu, and
/// whether it is at first.
type Part = (&'static str, &'static str, bool);

impl What {
    fn title(self) -> &'static str {
        match self {
            What::Cpu => "Processor",
            What::Gpu => "Graphics",
            What::Memory => "Memory",
            What::Disk => "Drives",
            What::Network => "Network",
            What::System => "This PC",
            What::Sensors => "Temperatures",
            What::Programs => "Busiest programs",
            What::Batteries => "Batteries",
            What::Pc => "This PC",
        }
    }

    fn glyph(self) -> char {
        match self {
            What::Cpu => '\u{E950}',
            What::Gpu => '\u{E7F4}',
            What::Memory => '\u{E964}',
            What::Disk => '\u{EDA2}',
            What::Network => '\u{E968}',
            What::System | What::Pc => '\u{E977}',
            What::Sensors => '\u{E9CA}',
            What::Programs => '\u{E9D9}',
            What::Batteries => '\u{E83F}',
        }
    }

    fn hue(self) -> Hue {
        match self {
            What::Cpu | What::System | What::Pc => Hue::Blue,
            What::Gpu => Hue::Green,
            What::Memory => Hue::Purple,
            What::Disk => Hue::Yellow,
            What::Network => Hue::Cyan,
            What::Sensors => Hue::Orange,
            What::Programs => Hue::Pink,
            What::Batteries => Hue::Green,
        }
    }

    fn styles(self) -> &'static [Style] {
        use Style::*;
        match self {
            What::Pc => &[Numbers],
            What::Programs => &[Bars, Blocks, Rings, Numbers, Minimal],
            What::Batteries => &[Bars, Blocks, Rings, Dials, Numbers, Minimal],
            _ => &[Graph, Rings, Dials, Bars, Blocks, Numbers, Minimal],
        }
    }

    fn style(self) -> Style {
        match self {
            What::Cpu | What::Gpu | What::Network => Style::Graph,
            What::Memory | What::Disk | What::Sensors => Style::Bars,
            What::Programs | What::Batteries => Style::Bars,
            What::System => Style::Rings,
            What::Pc => Style::Numbers,
        }
    }

    fn every(self) -> u32 {
        match self {
            What::Programs => 5000,
            What::Batteries => 60_000,
            What::Pc => 30_000,
            _ => 2000,
        }
    }

    fn parts(self) -> &'static [Part] {
        match self {
            What::Cpu => &[
                ("cores", "Each core", true),
                ("clock", "Speed", true),
                ("heat", "Temperature", true),
                ("power", "Power", true),
            ],
            What::Gpu => &[
                ("memory", "Video memory", true),
                ("heat", "Temperature", true),
                ("fan", "Fan", true),
                ("power", "Power", true),
                ("clock", "Speed", false),
            ],
            What::Memory => &[
                ("free", "Free", true),
                ("cached", "Cached", true),
                ("committed", "Committed", true),
            ],
            What::Disk => &[("speed", "Speed", true), ("heat", "Temperature", true)],
            What::Network => &[
                ("today", "Today", true),
                ("total", "Since it connected", false),
                ("address", "Address", true),
                ("ping", "Ping to the router", false),
                ("bits", "In bits per second", false),
            ],
            What::System => &[
                ("cpu", "Processor", true),
                ("gpu", "Graphics card", true),
                ("memory", "Memory", true),
                ("disk", "Drive", true),
                ("network", "Network", true),
                ("heat", "Temperatures", true),
            ],
            What::Pc => &[
                ("windows", "Windows", true),
                ("cpu", "Processor", true),
                ("gpu", "Graphics card", true),
                ("board", "Board", false),
                ("memory", "Memory", true),
                ("uptime", "On for", true),
                ("address", "Address", true),
            ],
            What::Sensors | What::Programs | What::Batteries => &[],
        }
    }

    /// Several things of one kind, rather than one with its details.
    fn several(self) -> bool {
        matches!(
            self,
            What::Disk | What::System | What::Sensors | What::Programs | What::Batteries
        )
    }

    /// Where more of it is: a program of ours, and what it is started with.
    fn more(self) -> (&'static str, &'static str) {
        match self {
            What::Cpu => ("crowshell-tasks.exe", "performance cpu"),
            What::Gpu => ("crowshell-tasks.exe", "performance gpu"),
            What::Memory => ("crowshell-tasks.exe", "performance memory"),
            What::Disk => ("crowshell-tasks.exe", "performance disk"),
            What::Network => ("crowshell-tasks.exe", "performance network"),
            What::System => ("crowshell-tasks.exe", "performance"),
            What::Sensors => ("crowshell-tasks.exe", "sensors"),
            What::Programs => ("crowshell-tasks.exe", "processes"),
            What::Batteries => ("crowshell-settings.exe", "mouse"),
            What::Pc => ("crowshell-settings.exe", "system"),
        }
    }
}

/// One of the things a gadget shows.
#[derive(Clone, PartialEq, Debug, Default)]
struct Gauge {
    /// What its history goes by.
    key: String,
    name: String,
    /// A few words more.
    note: String,
    /// What there is of it, with its unit.
    text: (String, &'static str),
    /// How much that is: 0 to 1.
    part: f32,
    hue: Hue,
    glyph: char,
}

/// What a reading says.
#[derive(Clone, PartialEq, Debug, Default)]
struct Page {
    title: String,
    sub: String,
    gauges: Vec<Gauge>,
    cores: Vec<f32>,
    facts: Vec<(&'static str, String)>,
    /// Room for so many facts, also while they aren't known.
    slots: usize,
    /// What comes in and goes out.
    flow: Option<(String, String)>,
    /// What the height of the graph is.
    scale: String,
    /// What there is instead of gauges.
    empty: &'static str,
}

pub struct Watch {
    what: What,
    style: Style,
    hue: Option<Hue>,
    back: Back,
    every: u32,
    parts: Vec<&'static str>,
    /// The drives, sensors or adapter chosen; none: those that are there at first.
    chosen: Vec<String>,
    sort: usize,
    count: usize,
    page: Page,
    /// The last readings of each gauge, by its key.
    past: HashMap<String, VecDeque<f32>>,
    /// The most that was ever moved at once lately: what a full ring means.
    peak: f64,
    /// What could be chosen in the menu that was opened last.
    offered: RefCell<Vec<String>>,
    last: Now,
}

/// What programs are sorted by.
const SORTS: [(&str, &str); 4] = [
    ("cpu", "Processor"),
    ("memory", "Memory"),
    ("gpu", "Graphics card"),
    ("disk", "Reading and writing"),
];

fn list(opts: &Opts, key: &str) -> Vec<String> {
    opts.get(key)
        .unwrap_or_default()
        .split('|')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// "12.4" and "MB/s".
fn rate(bytes: f64, in_bits: bool) -> (String, &'static str) {
    let (units, step) = match in_bits {
        true => (["kb/s", "Mb/s", "Gb/s"], 1000.0),
        false => (["KB/s", "MB/s", "GB/s"], 1024.0),
    };
    let v = if in_bits { bytes * 8.0 } else { bytes } / step;
    let (v, unit) = match v {
        v if v < 999.5 => (v, units[0]),
        v if v < 999.5 * step => (v / step, units[1]),
        v => (v / step / step, units[2]),
    };
    let digits = match v {
        v if unit == units[0] && (0.05..10.0).contains(&v) => format!("{v:.1}"),
        v if unit == units[0] || v >= 99.5 => format!("{v:.0}"),
        v if v >= 9.95 => format!("{v:.1}"),
        v => format!("{v:.2}"),
    };
    (digits, unit)
}

fn rate_text(bytes: f64, in_bits: bool) -> String {
    let (d, u) = rate(bytes, in_bits);
    format!("{d} {u}")
}

/// The next round figure, in bytes: what a graph's height is.
fn round_up(v: f64) -> f64 {
    let mut unit = 1024.0;
    loop {
        for m in [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0] {
            // Less than 100 KB a second is next to nothing.
            if v <= unit * m && unit * m >= 102_400.0 {
                return unit * m;
            }
        }
        unit *= 1024.0;
    }
}

/// "27.1" of bytes, in GB, without the unit.
fn gb(n: u64) -> String {
    let v = n as f64 / (1u64 << 30) as f64;
    if v >= 99.5 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// "3 d 4 h".
fn time_text(seconds: u64) -> String {
    let (d, h, m) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, h) => format!("{h} h {m} min"),
        (1, h) => format!("1 day {h} h"),
        (d, h) => format!("{d} days {h} h"),
    }
}

fn percent(v: f32) -> (String, &'static str) {
    (format!("{v:.0}"), "%")
}

fn celsius(v: f32) -> String {
    format!("{v:.0}°")
}

impl Watch {
    pub fn new(what: What, opts: &Opts) -> Self {
        let mut w = Self {
            what,
            style: what.style(),
            hue: None,
            back: Back::Dark,
            every: what.every(),
            parts: Vec::new(),
            chosen: Vec::new(),
            sort: 0,
            count: 5,
            page: Page::default(),
            past: HashMap::new(),
            peak: 0.0,
            offered: RefCell::default(),
            last: Now::default(),
        };
        if what == What::Disk {
            // As large from the start as it will be.
            let disk = |letter| Disk {
                letter,
                ..Default::default()
            };
            w.last.disks = crate::sources::letters().into_iter().map(disk).collect();
        }
        w.read(opts);
        w
    }

    fn read(&mut self, opts: &Opts) {
        let what = self.what;
        let style = opts.get("style").unwrap_or_default();
        let style = STYLES.iter().find(|s| s.1 == style).map(|s| s.0);
        self.style = style
            .filter(|s| what.styles().contains(s))
            .unwrap_or(what.style());
        let hue = opts.get("color").unwrap_or_default();
        self.hue = Hue::ALL.iter().find(|h| h.1 == hue).map(|h| h.0);
        let back = opts.get("back").unwrap_or_default();
        let back = Back::ALL.iter().find(|b| b.1 == back);
        self.back = back.map_or(Back::Dark, |b| b.0);
        let every = opts.number("every").map(|n| (n * 1000.0) as u32);
        self.every = every
            .filter(|n| EVERY.iter().any(|e| e.0 == *n))
            .unwrap_or(what.every());
        let parts = what.parts().iter();
        self.parts = match opts.get("show") {
            Some(v) => {
                let on: Vec<&str> = v.split('|').collect();
                parts.filter(|p| on.contains(&p.0)).map(|p| p.0).collect()
            }
            None => parts.filter(|p| p.2).map(|p| p.0).collect(),
        };
        self.chosen = list(opts, "chosen");
        let sort = opts.get("by").unwrap_or_default();
        self.sort = SORTS.iter().position(|s| s.0 == sort).unwrap_or(0);
        self.count = opts
            .number("count")
            .map(|n| n as usize)
            .filter(|n| COUNTS.contains(n))
            .unwrap_or(5);
        let page = self.page_of(&Now::default());
        // What was known stays until the next reading, if the new settings need no other.
        self.page = match self.last == Now::default() {
            true => page,
            false => self.page_of(&self.last),
        };
    }

    fn shows(&self, part: &str) -> bool {
        self.parts.contains(&part)
    }

    /// What of the PC this needs.
    fn want(&self) -> Want {
        let mut b = 0;
        let mut add = |on: bool, bits: u32| b |= if on { bits } else { 0 };
        match self.what {
            What::Cpu => {
                add(true, bits::CPU | bits::PC);
                let cores = matches!(self.style, Style::Graph | Style::Bars | Style::Blocks);
                add(self.shows("cores") && cores, bits::CORES);
                add(self.shows("clock"), bits::CLOCK);
                add(self.shows("heat"), bits::HEAT);
                add(self.shows("power"), bits::CPU_POWER);
            }
            What::Gpu => add(true, bits::GPU),
            What::Memory => add(true, bits::MEMORY),
            What::Disk => {
                add(true, bits::DISKS | bits::SPACE);
                add(self.shows("heat"), bits::DISK_HEAT);
            }
            What::Network => {
                add(true, bits::NETWORK);
                add(self.shows("today"), bits::TODAY);
                add(self.shows("ping"), bits::PING);
            }
            What::System => {
                add(self.shows("cpu"), bits::CPU);
                add(self.shows("cpu") && self.shows("heat"), bits::HEAT);
                add(self.shows("gpu"), bits::GPU);
                add(self.shows("memory"), bits::MEMORY);
                add(self.shows("disk"), bits::SPACE);
                add(self.shows("network"), bits::NETWORK);
            }
            What::Sensors => add(true, self.sensor_bits()),
            What::Programs => {
                add(true, bits::PROGRAMS);
                add(self.sort == 2, bits::PROGRAMS_GPU);
                add(self.sort == 3, bits::PROGRAMS_DISK);
            }
            What::Batteries => add(true, bits::BATTERIES),
            What::Pc => {
                add(true, bits::PC);
                add(self.shows("memory"), bits::MEMORY);
                add(self.shows("address"), bits::NETWORK);
            }
        }
        Want {
            bits: b,
            every_ms: self.every,
        }
    }

    fn sensor_bits(&self) -> u32 {
        if self.chosen.is_empty() {
            return bits::GPU | bits::HEAT | bits::FANS | bits::DISKS | bits::DISK_HEAT;
        }
        let mut b = 0;
        for id in &self.chosen {
            b |= match id.as_str() {
                id if id.starts_with("gpu") => bits::GPU,
                id if id.starts_with("disk:") => bits::DISKS | bits::DISK_HEAT,
                id if id.starts_with("fan:") => bits::FANS,
                _ => bits::HEAT,
            };
        }
        b
    }

    fn subscribe(&self, cx: &Cx<'_>) {
        cx.shared.live.want(cx.shared, cx.id, cx.win, self.want());
    }

    /// The color of a thing: the user's, or its own.
    fn tint(&self, own: Hue) -> Hue {
        self.hue.unwrap_or(own)
    }

    fn gauge(&self, key: &str, name: &str, part: f32, text: (String, &'static str)) -> Gauge {
        Gauge {
            key: key.into(),
            name: name.into(),
            text,
            part,
            hue: self.tint(self.what.hue()),
            glyph: self.what.glyph(),
            ..Default::default()
        }
    }

    /// What a reading says, here.
    fn page_of(&self, now: &Now) -> Page {
        let mut p = Page {
            title: self.what.title().into(),
            ..Default::default()
        };
        match self.what {
            What::Cpu => self.cpu_page(now, &mut p),
            What::Gpu => self.gpu_page(now, &mut p),
            What::Memory => self.memory_page(now, &mut p),
            What::Disk => self.disk_page(now, &mut p),
            What::Network => self.network_page(now, &mut p),
            What::System => self.system_page(now, &mut p),
            What::Sensors => self.sensors_page(now, &mut p),
            What::Programs => self.programs_page(now, &mut p),
            What::Batteries => self.batteries_page(now, &mut p),
            What::Pc => self.pc_page(now, &mut p),
        }
        p
    }

    fn cpu_page(&self, now: &Now, p: &mut Page) {
        p.sub.clone_from(&now.pc.cpu);
        let load = now.cpu.unwrap_or(0.0);
        p.gauges = vec![self.gauge("cpu", "CPU", load / 100.0, percent(load))];
        if self.shows("cores") {
            // As many steps as one can see.
            let step = |c: &f32| (c / 5.0).round() / 20.0;
            p.cores = now.cores.iter().map(step).collect();
        }
        for (key, label, text) in [
            (
                "clock",
                "Speed",
                now.mhz.map(|m| format!("{:.2} GHz", m / 1000.0)),
            ),
            ("heat", "Temperature", now.cpu_celsius().map(celsius)),
            ("power", "Power", now.cpu_watts.map(|w| format!("{w:.0} W"))),
        ] {
            if self.shows(key) {
                p.slots += 1;
                p.facts.extend(text.map(|t| (label, t)));
            }
        }
    }

    fn gpu_page(&self, now: &Now, p: &mut Page) {
        let g = now.gpu.clone().unwrap_or_default();
        p.sub = short(&g.name);
        let load = g.load.unwrap_or(0.0);
        p.gauges = vec![self.gauge("gpu", "GPU", load / 100.0, percent(load))];
        if self.shows("memory") {
            let used = g.used.unwrap_or(0);
            let part = used as f32 / g.total.max(1) as f32;
            let mut m = self.gauge("vram", "Video memory", part, (String::new(), ""));
            m.text = (format!("{} / {}", gb(used), gb(g.total)), " GB");
            m.hue = self.tint(Hue::Purple);
            p.gauges.push(m);
        }
        let power = match (g.watts, g.power) {
            (Some(w), _) => Some(format!("{w:.0} W")),
            (None, Some(p)) => Some(format!("{p:.0}%")),
            _ => None,
        };
        for (key, label, text) in [
            ("heat", "Temperature", g.celsius.map(celsius)),
            ("fan", "Fan", g.rpm.map(|r| format!("{r} rpm"))),
            ("power", "Power", power),
            ("clock", "Speed", g.mhz.map(|m| format!("{m:.0} MHz"))),
        ] {
            if self.shows(key) {
                p.slots += 1;
                p.facts.extend(text.map(|t| (label, t)));
            }
        }
    }

    fn memory_page(&self, now: &Now, p: &mut Page) {
        let m = now.memory.unwrap_or_default();
        let part = m.used as f32 / m.total.max(1) as f32;
        if m.total > 0 {
            p.sub = format!("{} of {} GB", gb(m.used), gb(m.total));
        }
        p.gauges = vec![self.gauge("memory", "RAM", part, percent(part * 100.0))];
        for (key, label, n) in [
            ("free", "Free", m.total - m.used),
            ("cached", "Cached", m.cached),
            ("committed", "Committed", m.committed),
        ] {
            if self.shows(key) {
                p.slots += 1;
                if m.total > 0 {
                    p.facts.push((label, format!("{} GB", gb(n))));
                }
            }
        }
    }

    fn disk_page(&self, now: &Now, p: &mut Page) {
        let mut sum = (0.0, 0.0);
        for d in &now.disks {
            let key = d.letter.to_string();
            if !self.chosen.is_empty() && !self.chosen.contains(&key) {
                continue;
            }
            sum = (sum.0 + d.read, sum.1 + d.written);
            let part = d.space.map_or(0.0, |(free, all)| {
                all.saturating_sub(free) as f32 / all.max(1) as f32
            });
            let mut g = self.gauge(&key, &format!("{}:", d.letter), part, percent(part * 100.0));
            g.part = (part * 400.0).round() / 400.0;
            match part {
                f if f >= 0.95 => g.hue = Hue::Red,
                f if f >= 0.88 => g.hue = Hue::Orange,
                _ => {}
            }
            let busy = d.read + d.written;
            let free = d.space.map(|(f, _)| format!("{} free", bytes_text(f)));
            g.note = match free {
                _ if self.shows("speed") && busy >= 100.0 * 1024.0 => rate_text(busy, false),
                Some(f) => f,
                None => String::new(),
            };
            if self.shows("heat")
                && let Some(c) = d.celsius
            {
                g.note = match g.note.as_str() {
                    "" => celsius(c),
                    n => format!("{n}  ·  {}", celsius(c)),
                };
            }
            p.gauges.push(g);
        }
        if self.shows("speed") && !now.disks.is_empty() {
            p.sub = format!(
                "Reads {}, writes {}",
                rate_text(sum.0, false),
                rate_text(sum.1, false)
            );
        }
        p.empty = "Looking for drives";
    }

    /// The adapter chosen, or all of them together.
    fn net(&self, now: &Now) -> Option<Net> {
        if let Some(n) = now.nets.iter().find(|n| self.chosen.contains(&n.name)) {
            return Some(n.clone());
        }
        let mut sum = now.nets.iter().max_by_key(|n| n.received)?.clone();
        sum.down = now.nets.iter().map(|n| n.down).sum();
        sum.up = now.nets.iter().map(|n| n.up).sum();
        sum.received = now.nets.iter().map(|n| n.received).sum();
        sum.sent = now.nets.iter().map(|n| n.sent).sum();
        sum.ip = sum
            .ip
            .or_else(|| now.nets.iter().find_map(|n| n.ip.clone()));
        Some(sum)
    }

    fn network_page(&self, now: &Now, p: &mut Page) {
        let n = self.net(now);
        p.sub = match &n {
            Some(n) if n.speed > 0 => format!("{}, {}", n.name, adapters::speed_text(n.speed)),
            Some(n) => n.name.clone(),
            None => "Not connected".into(),
        };
        let n = n.unwrap_or_default();
        let in_bits = self.shows("bits");
        let peak = round_up(self.peak.max(n.down).max(n.up));
        let part = |v: f64| (v / peak) as f32;
        let down = self.gauge("down", "Down", part(n.down), rate(n.down, in_bits));
        let mut up = self.gauge("up", "Up", part(n.up), rate(n.up, in_bits));
        up.hue = match self.tint(Hue::Pink) {
            h if h == down.hue => Hue::White,
            h => h,
        };
        p.gauges = vec![down, up];
        p.scale = rate_text(peak, in_bits);
        p.flow = Some((rate_text(n.down, in_bits), rate_text(n.up, in_bits)));
        let both = |(d, u): (u64, u64)| bytes_text(d + u);
        let ping = now.ping.map(|ms| match ms {
            Some(ms) => format!("{ms:.1} ms"),
            None => "no answer".into(),
        });
        for (key, label, text) in [
            ("today", "Today", now.today.map(both)),
            (
                "total",
                "Since start",
                (n.received > 0).then(|| both((n.received, n.sent))),
            ),
            ("ping", "Ping", ping),
            ("address", "Address", n.ip),
        ] {
            if self.shows(key) {
                p.slots += 1;
                p.facts.extend(text.map(|t| (label, t)));
            }
        }
    }

    fn system_page(&self, now: &Now, p: &mut Page) {
        p.title.clear();
        let warm = self.shows("heat");
        let heat = |c: Option<f32>| c.filter(|_| warm).map(celsius).unwrap_or_default();
        let mut add = |what: What, key: &str, name: &str, part: f32, note: String| {
            let g = Gauge {
                note,
                hue: self.tint(what.hue()),
                glyph: what.glyph(),
                ..self.gauge(key, name, part, percent(part * 100.0))
            };
            p.gauges.push(g);
        };
        if self.shows("cpu") {
            let load = now.cpu.unwrap_or(0.0) / 100.0;
            add(What::Cpu, "cpu", "CPU", load, heat(now.cpu_celsius()));
        }
        if self.shows("gpu") {
            let g = now.gpu.clone().unwrap_or_default();
            let load = g.load.unwrap_or(0.0) / 100.0;
            add(What::Gpu, "gpu", "GPU", load, heat(g.celsius));
        }
        if self.shows("memory") {
            let m = now.memory.unwrap_or_default();
            let part = m.used as f32 / m.total.max(1) as f32;
            let note = match m.total {
                0 => String::new(),
                _ => format!("{} GB", gb(m.used)),
            };
            add(What::Memory, "memory", "RAM", part, note);
        }
        if self.shows("disk") {
            let d = now.disks.iter().find(|d| match self.chosen.first() {
                Some(l) => *l == d.letter.to_string(),
                None => true,
            });
            let space = d.and_then(|d| d.space);
            let (free, all) = space.unwrap_or_default();
            let part = all.saturating_sub(free) as f32 / all.max(1) as f32;
            let name = d.map_or("Disk".into(), |d| format!("{}:", d.letter));
            let note = space.map_or(String::new(), |s| format!("{} GB", gb(s.0)));
            add(What::Disk, "disk", &name, part, note);
        }
        if self.shows("network") {
            let n = now.nets.iter();
            let (d, u) = n.fold((0.0, 0.0), |(d, u), n| (d + n.down, u + n.up));
            p.flow = Some((rate_text(d, false), rate_text(u, false)));
        }
        p.empty = "Nothing chosen";
    }

    /// Every sensor there is: id, name, and what it says.
    fn sensors(now: &Now) -> Vec<(String, Gauge)> {
        let mut v = Vec::new();
        let mut add = |id: String, name: String, value: f32, fan: bool| {
            let (text, part, hue, glyph) = match fan {
                true => (
                    (format!("{value:.0}"), " rpm"),
                    value / 3000.0,
                    Hue::Cyan,
                    '\u{E9CA}',
                ),
                false => (
                    (format!("{value:.0}"), "°"),
                    value / 100.0,
                    Hue::by_heat(value),
                    '\u{E9CA}',
                ),
            };
            let g = Gauge {
                key: id.clone(),
                name,
                text,
                part,
                hue,
                glyph,
                ..Default::default()
            };
            v.push((id, g));
        };
        let cpu = |h: &&live::Heat| h.id == live::CPU_HEAT;
        for h in now.heat.iter().filter(cpu) {
            add(h.id.clone(), h.name.clone(), h.celsius, false);
        }
        if let Some(g) = &now.gpu {
            if let Some(c) = g.celsius {
                add("gpu".into(), "Graphics card".into(), c, false);
            }
            if let Some(rpm) = g.rpm {
                add("gpu-fan".into(), "Graphics fan".into(), rpm as f32, true);
            }
        }
        for d in &now.disks {
            if let Some(c) = d.celsius {
                let name = format!("Drive {}:", d.letter);
                add(format!("disk:{}", d.letter), name, c, false);
            }
        }
        for h in now.heat.iter().filter(|h| !cpu(h)) {
            add(h.id.clone(), h.name.clone(), h.celsius, false);
        }
        for f in &now.fans {
            add(f.id.clone(), f.name.clone(), f.rpm as f32, true);
        }
        v
    }

    fn sensors_page(&self, now: &Now, p: &mut Page) {
        let all = Self::sensors(now);
        let first = |id: &str, g: &Gauge| {
            id == live::CPU_HEAT
                || id == "gpu"
                || id.starts_with("disk:")
                || ((id.starts_with("fan:") || id == "gpu-fan") && g.part > 0.0)
        };
        for (id, mut g) in all {
            let on = match self.chosen.is_empty() {
                true => first(&id, &g) && p.gauges.len() < 8,
                false => self.chosen.contains(&id),
            };
            if on {
                g.hue = self.tint(g.hue);
                p.gauges.push(g);
            }
        }
        p.empty = "Reading the sensors";
    }

    fn programs_page(&self, now: &Now, p: &mut Page) {
        let by = |x: &Program| match self.sort {
            1 => x.memory as f64,
            2 => f64::from(x.gpu),
            3 => x.disk,
            _ => f64::from(x.cpu),
        };
        p.sub = match self.sort {
            1 => "by memory",
            2 => "by graphics card",
            3 => "by reading and writing",
            _ => "by processor",
        }
        .into();
        let mut v: Vec<&Program> = now.programs.iter().collect();
        v.sort_by(|a, b| by(b).total_cmp(&by(a)).then_with(|| a.name.cmp(&b.name)));
        let most = v.first().map_or(0.0, |x| by(x));
        for x in v.into_iter().take(self.count) {
            let n = by(x);
            let (text, whole) = match self.sort {
                1 => {
                    let s = bytes_text(x.memory);
                    let (d, u) = s.split_once(' ').unwrap_or((&s, ""));
                    let unit = match u {
                        "GB" => " GB",
                        "MB" => " MB",
                        _ => " KB",
                    };
                    ((d.to_string(), unit), most)
                }
                3 => (rate(x.disk, false), most.max(64.0 * 1024.0)),
                _ => ((format!("{n:.1}"), "%"), most.max(10.0)),
            };
            let part = (n / whole.max(1.0)) as f32;
            p.gauges.push(self.gauge(&x.path, &x.name, part, text));
        }
        p.empty = "One moment";
    }

    fn batteries_page(&self, now: &Now, p: &mut Page) {
        p.empty = match &now.batteries {
            Some(_) => "Nothing here has a battery",
            None => "Asking what is connected",
        };
        for i in now.batteries.iter().flatten() {
            let Some(b) = i.battery else { continue };
            let mut g = self.gauge(
                &i.name,
                &i.name,
                f32::from(b.percent) / 100.0,
                percent(f32::from(b.percent)),
            );
            g.hue = match b.percent {
                _ if b.charging => Hue::Cyan,
                0..=15 => Hue::Red,
                16..=35 => Hue::Orange,
                _ => self.tint(Hue::Green),
            };
            if b.charging {
                g.note = "charging".into();
            } else if b.roughly {
                g.note = "about".into();
            }
            use crow_peripherals::Kind::*;
            g.glyph = match i.kind {
                Mouse => '\u{E962}',
                Keyboard => '\u{E92E}',
                Headset => '\u{E95B}',
                Controller => '\u{E7FC}',
                Battery => '\u{E83F}',
                Other => '\u{E772}',
            };
            p.gauges.push(g);
        }
    }

    fn pc_page(&self, now: &Now, p: &mut Page) {
        p.title = match now.pc.name.as_str() {
            "" => "This PC".into(),
            n => n.to_string(),
        };
        let m = now.memory.unwrap_or_default();
        let address = now.nets.iter().find_map(|n| n.ip.clone());
        for (key, label, text) in [
            ("windows", "Windows", now.pc.windows.replace("Windows ", "")),
            ("cpu", "Processor", now.pc.cpu.clone()),
            ("gpu", "Graphics", now.pc.gpu.clone()),
            ("board", "Board", now.pc.board.clone()),
            ("memory", "Memory", format!("{} GB", gb(m.total))),
            ("uptime", "On for", time_text(now.uptime)),
            ("address", "Address", address.unwrap_or_default()),
        ] {
            if self.shows(key) {
                p.slots += 1;
                p.facts.push((label, text));
            }
        }
    }

    /// Remembers a reading. Whether a graph looks another way for it.
    fn remember(&mut self, now: &Now) -> bool {
        if self.style != Style::Graph {
            return false;
        }
        if self.what == What::Network {
            let n = self.net(now).unwrap_or_default();
            let mut changed = false;
            for (key, v) in [("down", n.down), ("up", n.up)] {
                changed |= push(&mut self.past, key, v as f32);
            }
            let most = self.past.values().flatten().copied().fold(0.0, f32::max);
            self.peak = f64::from(most);
            return changed;
        }
        if self.what == What::Disk {
            let mut changed = false;
            for d in &now.disks {
                let key = d.letter.to_string();
                // Little is seen too.
                let v = (d.busy / 100.0).sqrt();
                changed |= push(&mut self.past, &key, v);
            }
            return changed;
        }
        let parts: Vec<(String, f32)> = self
            .page
            .gauges
            .iter()
            .map(|g| (g.key.clone(), g.part))
            .collect();
        let mut changed = false;
        for (key, v) in &parts {
            changed |= push(&mut self.past, key, *v);
        }
        self.past.retain(|k, _| parts.iter().any(|(p, _)| p == k));
        changed
    }

    /// The last readings of a gauge, as parts of `whole`.
    fn points(&self, key: &str, whole: f32) -> Vec<f32> {
        let v = self.past.get(key);
        v.map_or(Vec::new(), |v| v.iter().map(|x| x / whole).collect())
    }

    // Measures.

    fn facts_height(&self) -> f32 {
        self.page.slots.div_ceil(3) as f32 * 30.0
    }

    /// Two lines for each, rather than one.
    fn two_lines(&self) -> bool {
        self.what == What::Disk
    }

    /// How many things there are, or will be.
    fn many(&self) -> usize {
        match self.what {
            What::Programs => self.count,
            _ => self.page.gauges.len().max(1),
        }
    }

    fn grid(&self) -> (usize, usize) {
        let n = self.many();
        let across = match (self.style, n) {
            (Style::Numbers, _) | (Style::Dials, 2 | 4) => 2,
            (Style::Dials, n) => n.min(3),
            // Their names are long.
            (_, n) if matches!(self.what, What::Sensors | What::Programs | What::Batteries) => {
                n.min(3)
            }
            (_, 1..=4) => n.min(4),
            (_, 5 | 6) => 3,
            _ => 4,
        };
        (across, n.div_ceil(across))
    }

    fn head(&self) -> f32 {
        match (self.page.title.is_empty(), self.page.sub.is_empty()) {
            (true, _) => 12.0,
            _ if self.style == Style::Minimal => 32.0,
            _ => 42.0,
        }
    }

    fn height(&self) -> f32 {
        let facts = self.facts_height();
        let flow = match self.what {
            What::System if self.page.flow.is_some() => 26.0,
            _ => 0.0,
        };
        if self.what == What::Pc {
            return 42.0 + self.page.slots as f32 * 19.0 + 9.0;
        }
        let n = self.many() as f32;
        if self.what.several() {
            let rows = self.grid().1 as f32;
            let body = match self.style {
                Style::Bars | Style::Blocks if self.two_lines() => n * 33.0,
                Style::Bars | Style::Blocks => n * 23.0,
                Style::Minimal => n * 30.0,
                Style::Graph => n * 30.0,
                Style::Rings => rows * 78.0,
                Style::Dials => rows * self.dial_height(),
                Style::Numbers => rows * 38.0,
            };
            return self.head() + body + flow + 8.0;
        }
        let extra = match self.what {
            What::Cpu if self.shows("cores") => 25.0,
            What::Gpu if n > 1.0 => 24.0,
            _ => 0.0,
        };
        match self.style {
            Style::Graph => 42.0 + 52.0 + 8.0 + extra + facts + 6.0,
            Style::Minimal => 94.0,
            Style::Bars | Style::Blocks => {
                let bars = match self.what {
                    What::Network => 50.0,
                    _ => 18.0,
                };
                42.0 + bars + extra + facts + 6.0
            }
            Style::Rings | Style::Dials => 112.0,
            Style::Numbers => 56.0,
        }
    }

    // Drawing.

    fn header(&self, ink: &mut Ink<'_, '_>) {
        let p = &self.page;
        if p.title.is_empty() {
            return;
        }
        let hue = self.tint(self.what.hue());
        if self.style == Style::Minimal {
            let t = Type::text(9.5).semibold();
            let at = Rect::new(PAD, 11.0, INNER, 13.0);
            return ink.text(&Self::caps(&p.title), t, at, ink.tone(hue));
        }
        ink.badge(Rect::new(PAD, 11.0, 22.0, 22.0), self.what.glyph(), hue);
        let x = PAD + 30.0;
        let room = W
            - x
            - PAD
            - if self.what.several() || self.what == What::Pc {
                0.0
            } else {
                66.0
            };
        let y = if p.sub.is_empty() { 14.0 } else { 8.0 };
        let t = Type::text(12.5).semibold();
        ink.text(&p.title, t, Rect::new(x, y, room, 16.0), ink.strong());
        let at = Rect::new(x, 23.0, room, 13.0);
        ink.text(&p.sub, Type::text(9.5), at, ink.soft());
        if self.what == What::Network {
            self.rates(ink);
        } else if !self.what.several()
            && let Some(g) = p.gauges.first()
        {
            let text = (g.text.0.as_str(), g.text.1);
            ink.figure(text, 22.0, W - PAD, 7.0, 1.0);
        }
    }

    /// What comes in and goes out, at the right of the header.
    fn rates(&self, ink: &mut Ink<'_, '_>) {
        let Some((down, up)) = &self.page.flow else {
            return;
        };
        let t = Type::text(11.5).semibold().right();
        let g = &self.page.gauges;
        for (i, (arrow, text)) in [("\u{2193}", down), ("\u{2191}", up)].iter().enumerate() {
            let y = 8.0 + 15.0 * i as f32;
            let hue = g.get(i).map_or(Hue::Cyan, |g| g.hue);
            let at = Rect::new(W - PAD - 82.0, y, 82.0, 15.0);
            ink.text(text, t, at, ink.strong());
            let w = ink.kit.measure(text, t);
            let at = Rect::new(W - PAD - w - 14.0, y, 10.0, 15.0);
            ink.text(arrow, t, at, ink.tone(hue));
        }
    }

    /// Facts side by side, three in a row.
    fn facts(&self, ink: &mut Ink<'_, '_>, y: f32) {
        let (small, big) = (Type::text(9.0), Type::text(11.5).semibold());
        for (row, part) in self.page.facts.chunks(3).enumerate() {
            let y = y + row as f32 * 30.0;
            let widths: Vec<f32> = part
                .iter()
                .map(|(l, v)| ink.kit.measure(l, small).max(ink.kit.measure(v, big)) + 1.0)
                .collect();
            let sum: f32 = widths.iter().sum();
            // Three thirds, unless one needs more room.
            let third = INNER / 3.0;
            let wide = widths.iter().any(|w| *w > third - 4.0);
            let gap = match part.len() {
                1 => 0.0,
                n => (INNER - sum).max(0.0) / (n - 1) as f32,
            };
            let mut x = PAD;
            for (i, ((label, value), w)) in part.iter().zip(&widths).enumerate() {
                let (at, w) = match wide {
                    true => (x, *w),
                    false => (PAD + third * i as f32, third),
                };
                x += w + gap;
                ink.text(label, small, Rect::new(at, y, w + 2.0, 12.0), ink.soft());
                ink.text(
                    value,
                    big,
                    Rect::new(at, y + 11.5, w + 2.0, 15.0),
                    ink.strong(),
                );
            }
        }
    }

    /// The cores, or the video memory: under the graph or bar.
    fn extra(&self, ink: &mut Ink<'_, '_>, y: f32) {
        let p = &self.page;
        if self.what == What::Cpu && self.shows("cores") {
            let hue = self.tint(Hue::Blue);
            ink.columns(Rect::new(PAD, y, INNER, 17.0), &p.cores, hue);
        }
        if self.what == What::Gpu
            && let Some(g) = p.gauges.get(1)
        {
            let t = Type::text(9.0);
            ink.text(&g.name, t, Rect::new(PAD, y, 100.0, 12.0), ink.soft());
            let text = format!("{}{}", g.text.0, g.text.1);
            let at = Rect::new(W - PAD - 110.0, y, 110.0, 12.0);
            ink.text(&text, t.semibold().right(), at, ink.strong());
            ink.bar(Rect::new(PAD, y + 13.0, INNER, 4.5), g.part, g.hue);
        }
    }

    fn extra_height(&self) -> f32 {
        match self.what {
            What::Cpu if self.shows("cores") => 25.0,
            What::Gpu if self.page.gauges.len() > 1 => 24.0,
            _ => 0.0,
        }
    }

    fn draw_graph(&self, ink: &mut Ink<'_, '_>) {
        let r = Rect::new(PAD, 42.0, INNER, 52.0);
        let p = &self.page;
        if self.what == What::Network {
            // What comes in stands on a line, what goes out hangs from it.
            let whole = round_up(self.peak) as f32;
            let line = r.y + 34.0;
            ink.plot(r, 0);
            ink.c.fill_rect(
                Rect::new(r.x, line, r.w, 1.0),
                Color::rgba(255, 255, 255, 0.10),
            );
            let above = Rect::new(r.x, r.y + 2.0, r.w, 32.0);
            let below = Rect::new(r.x, line + 1.0, r.w, 16.0);
            if let [down, up] = &p.gauges[..] {
                ink.graph(above, &self.points("down", whole), ROOM, down.hue, false);
                // Twice as tall as it is, so that little is seen.
                ink.graph(below, &self.points("up", whole), ROOM, up.hue, true);
            }
            let at = Rect::new(r.x + 6.0, r.y + 2.0, 100.0, 11.0);
            ink.text(&p.scale, Type::text(8.0), at, ink.soft());
        } else if let Some(g) = p.gauges.first() {
            ink.plot(r, 3);
            ink.graph(r, &self.points(&g.key, 1.0), ROOM, g.hue, false);
        }
        let y = r.bottom() + 8.0;
        self.extra(ink, y);
        self.facts(ink, y + self.extra_height());
    }

    fn draw_bars(&self, ink: &mut Ink<'_, '_>) {
        let p = &self.page;
        let mut y = 42.0;
        if self.what == What::Network {
            for g in &p.gauges {
                let t = Type::text(9.0);
                ink.text(&g.name, t, Rect::new(PAD, y, 100.0, 12.0), ink.soft());
                self.bar(ink, Rect::new(PAD, y + 14.0, INNER, 6.0), g);
                y += 24.0;
            }
        } else {
            if let Some(g) = p.gauges.first() {
                self.bar(ink, Rect::new(PAD, y, INNER, 8.0), g);
            }
            y += 18.0;
            self.extra(ink, y);
            y += self.extra_height();
        }
        self.facts(ink, y);
    }

    /// A ring or a dial, and what there is to say beside it.
    fn draw_round(&self, ink: &mut Ink<'_, '_>, dial: bool) {
        let p = &self.page;
        let Some(g) = p.gauges.first() else { return };
        let second = p.gauges.get(1);
        let center = (PAD + 43.0, 56.0);
        let (title, text) = match self.what {
            // The first of the two figures.
            What::Network => ("", (g.text.0.as_str(), "")),
            _ => (g.name.as_str(), (g.text.0.as_str(), g.text.1)),
        };
        if dial {
            ink.dial(center, 44.0, g.part, g.hue);
            ink.dial_figure(text, 14.0, center.0, center.1 + 19.0);
            if let Some(s) = second {
                let arc = |sweep: f32| crow_render::Arc {
                    center,
                    radius: 24.0,
                    from: -0.375 * core::f32::consts::TAU,
                    sweep: 0.75 * core::f32::consts::TAU * sweep,
                    width: 2.5,
                    round: true,
                };
                let (light, deep) = s.hue.colors();
                ink.c.arc(&arc(s.part.clamp(0.0, 1.0)), light, deep);
            }
        } else {
            ink.ring(center, 38.5, 8.0, g.part, g.hue);
            if let Some(s) = second {
                ink.ring(center, 28.5, 6.0, s.part, s.hue);
            }
            let (size, y) = if second.is_some() {
                (15.0, -14.0)
            } else {
                (20.0, -18.0)
            };
            ink.figure(text, size, center.0, center.1 + y, 0.5);
            let t = Type::text(8.5).center();
            let under = match self.what {
                What::Network => g.text.1,
                _ => title,
            };
            let y = center.1 + if second.is_some() { 5.0 } else { 8.0 };
            ink.text(
                under,
                t,
                Rect::new(center.0 - 24.0, y, 48.0, 11.0),
                ink.soft(),
            );
        }
        let x = 112.0;
        let room = W - PAD - x;
        let t = Type::text(12.5).semibold();
        ink.text(&p.title, t, Rect::new(x, 12.0, room, 16.0), ink.strong());
        ink.text(
            &p.sub,
            Type::text(9.5),
            Rect::new(x, 27.0, room, 13.0),
            ink.soft(),
        );
        let mut rows: Vec<(String, String, Option<Hue>)> = Vec::new();
        if self.what == What::Network {
            for g in &p.gauges {
                let text = format!("{} {}", g.text.0, g.text.1);
                rows.push((g.name.clone(), text, Some(g.hue)));
            }
        } else if let Some(s) = second {
            let text = format!("{}{}", s.text.0, s.text.1);
            rows.push(("Memory".into(), text, Some(s.hue)));
        }
        rows.extend(
            p.facts
                .iter()
                .map(|(l, v)| (l.to_string(), v.clone(), None)),
        );
        for (i, (label, value, hue)) in rows.iter().take(4).enumerate() {
            let y = 44.0 + i as f32 * 15.0;
            let mut lx = x;
            if let Some(h) = hue {
                ink.c.fill_ellipse(x + 3.0, y + 7.5, 2.5, 2.5, ink.tone(*h));
                lx += 9.0;
            }
            let at = Rect::new(lx, y, room, 15.0);
            ink.text(label, Type::text(10.0), at, ink.soft());
            let t = Type::text(10.5).semibold().right();
            ink.text(value, t, Rect::new(x, y, room, 15.0), ink.strong());
        }
    }

    fn draw_numbers(&self, ink: &mut Ink<'_, '_>) {
        let p = &self.page;
        let Some(g) = p.gauges.first() else { return };
        // The symbol, in a ring of how much there is.
        let center = (PAD + 16.0, 28.0);
        ink.ring(center, 15.0, 3.0, g.part, g.hue);
        let s = self.what.glyph().to_string();
        let at = Rect::new(center.0 - 12.0, center.1 - 12.0, 24.0, 24.0);
        ink.text(&s, Type::glyph(13.0), at, ink.tone(g.hue));
        let x = PAD + 42.0;
        if self.what == What::Network {
            let half = (W - x - PAD) / 2.0;
            for (i, g) in p.gauges.iter().enumerate() {
                let x = x + half * i as f32;
                let at = Rect::new(x, 10.0, half, 13.0);
                ink.text(&g.name, Type::text(10.0), at, ink.tone(g.hue));
                let text = (g.text.0.as_str(), g.text.1);
                ink.figure(text, 16.0, x, 22.0, 0.0);
            }
            return;
        }
        let room = W - x - PAD - 64.0;
        let t = Type::text(12.5).semibold();
        ink.text(&p.title, t, Rect::new(x, 12.0, room, 16.0), ink.strong());
        let facts: Vec<&str> = p.facts.iter().map(|(_, v)| v.as_str()).collect();
        let line = match (facts.is_empty(), self.what) {
            (false, What::Cpu | What::Gpu) => facts.join("  ·  "),
            _ => p.sub.clone(),
        };
        // As far as the figure lets it.
        let w = ink.kit.measure(&g.text.0, Type::display(24.0).semibold()) + 20.0;
        let at = Rect::new(x, 28.0, W - x - PAD - w, 14.0);
        ink.text(&line, Type::text(10.0), at, ink.soft());
        let text = (g.text.0.as_str(), g.text.1);
        ink.figure(text, 24.0, W - PAD, 11.0, 1.0);
    }

    fn draw_several(&self, ink: &mut Ink<'_, '_>) {
        let p = &self.page;
        let top = self.head();
        if p.gauges.is_empty() {
            let at = Rect::new(PAD, top, INNER, 22.0);
            ink.text(p.empty, Type::text(11.0), at, ink.soft());
        }
        match self.style {
            Style::Bars | Style::Blocks if self.two_lines() => self.draw_rows(ink, top),
            Style::Bars | Style::Blocks => self.draw_lines(ink, top),
            Style::Minimal => self.draw_threads(ink, top),
            Style::Graph => self.draw_sparks(ink, top),
            s => self.draw_grid(ink, top, s),
        }
        if self.what == What::System
            && let Some((down, up)) = &p.flow
        {
            let y = self.height() - 29.0;
            let half = INNER / 2.0;
            for (i, (arrow, text, hue)) in [
                ("\u{2193}", down, What::Network.hue()),
                ("\u{2191}", up, Hue::Pink),
            ]
            .into_iter()
            .enumerate()
            {
                let t = Type::text(11.0).semibold();
                let w = ink.kit.measure(text, t);
                let x = PAD + half * i as f32 + (half - w - 14.0) / 2.0;
                let hue = self.tint(hue);
                ink.text(arrow, t, Rect::new(x, y, 12.0, 16.0), ink.tone(hue));
                ink.text(text, t, Rect::new(x + 14.0, y, w + 4.0, 16.0), ink.strong());
            }
        }
    }

    /// A name, a bar and a figure on each line.
    fn draw_lines(&self, ink: &mut Ink<'_, '_>, top: f32) {
        let wide = matches!(self.what, What::Programs | What::Sensors | What::Batteries);
        let (name_w, text_w) = if wide { (102.0, 52.0) } else { (36.0, 38.0) };
        for (i, g) in self.page.gauges.iter().enumerate() {
            let y = top + i as f32 * 23.0;
            let mut x = PAD;
            if !matches!(self.what, What::Programs | What::Sensors) {
                let s = g.glyph.to_string();
                let at = Rect::new(x, y + 1.0, 16.0, 18.0);
                ink.text(&s, Type::glyph(12.0), at, ink.tone(g.hue));
                x += 22.0;
            }
            let t = Type::text(11.0);
            let name_w = name_w - (x - PAD) * if wide { 1.0 } else { 0.0 };
            ink.text(&g.name, t, Rect::new(x, y, name_w, 20.0), ink.strong());
            x += name_w + 6.0;
            let note_w = match self.what {
                What::System => 34.0,
                _ => 0.0,
            };
            let text = format!("{}{}", g.text.0, g.text.1);
            let right = W - PAD;
            let at = Rect::new(right - text_w - note_w, y, text_w, 20.0);
            ink.text(&text, t.semibold().right(), at, ink.strong());
            let note = Type::text(9.5).right();
            let at = Rect::new(right - note_w - 14.0, y + 0.5, note_w + 14.0, 20.0);
            if self.what == What::System {
                ink.text(&g.note, note, at, ink.soft());
            }
            let end = right - text_w - note_w - 2.0;
            let bar = Rect::new(x, y + 7.5, (end - x).max(10.0), 6.0);
            self.bar(ink, bar, g);
        }
    }

    /// The drives: two lines for each.
    fn draw_rows(&self, ink: &mut Ink<'_, '_>, top: f32) {
        for (i, g) in self.page.gauges.iter().enumerate() {
            let y = top + i as f32 * 33.0;
            let t = Type::text(11.0);
            ink.text(
                &g.name,
                t.semibold(),
                Rect::new(PAD, y, 30.0, 16.0),
                ink.strong(),
            );
            let at = Rect::new(PAD + 24.0, y, INNER - 60.0, 16.0);
            ink.text(&g.note, Type::text(10.0), at, ink.soft());
            let text = format!("{}{}", g.text.0, g.text.1);
            let at = Rect::new(W - PAD - 50.0, y, 50.0, 16.0);
            ink.text(&text, t.semibold().right(), at, ink.strong());
            self.bar(ink, Rect::new(PAD, y + 18.0, INNER, 6.0), g);
        }
    }

    /// A little graph on each line.
    fn draw_sparks(&self, ink: &mut Ink<'_, '_>, top: f32) {
        let wide = self.what == What::Sensors;
        let name_w = if wide { 92.0 } else { 34.0 };
        for (i, g) in self.page.gauges.iter().enumerate() {
            let y = top + i as f32 * 30.0;
            let t = Type::text(11.0);
            ink.text(&g.name, t, Rect::new(PAD, y, name_w, 24.0), ink.strong());
            let (text, text_w) = match self.what {
                What::Disk => (g.note.split("  ·").next().unwrap_or("").to_string(), 72.0),
                What::Sensors => (format!("{}{}", g.text.0, g.text.1), 58.0),
                _ => (format!("{}{}", g.text.0, g.text.1), 46.0),
            };
            let at = Rect::new(W - PAD - text_w, y, text_w, 24.0);
            let t = Type::text(if self.what == What::Disk { 10.0 } else { 11.5 });
            ink.text(&text, t.semibold().right(), at, ink.strong());
            let x = PAD + name_w + 4.0;
            let plot = Rect::new(x, y + 1.0, W - PAD - text_w - 8.0 - x, 23.0);
            ink.plot(plot, 0);
            ink.graph(plot, &self.points(&g.key, 1.0), SPARK, g.hue, false);
        }
    }

    /// Rings, dials or figures side by side.
    fn draw_grid(&self, ink: &mut Ink<'_, '_>, top: f32, style: Style) {
        let (across, _) = self.grid();
        let w = INNER / across as f32;
        let n = self.page.gauges.len();
        for (i, g) in self.page.gauges.iter().enumerate() {
            let row = i / across;
            // The last row may have fewer: in its middle.
            let here = (n - row * across).min(across);
            let start = match style {
                Style::Numbers => PAD,
                _ => PAD + (across - here) as f32 * w / 2.0,
            };
            let x = start + (i % across) as f32 * w;
            let row = row as f32;
            let mid = x + w / 2.0;
            let mut text = (g.text.0.as_str(), g.text.1.trim_start());
            let name = Type::text(10.0).center();
            let mut note = match self.what {
                What::Disk => g.note.split("  ·").next().unwrap_or("").to_string(),
                _ => g.note.clone(),
            };
            if style != Style::Numbers && text.1 == "rpm" {
                (text.1, note) = ("", "rpm".into());
            }
            match style {
                Style::Rings => {
                    let y = top + row * 78.0;
                    let r = if across >= 4 { 20.5 } else { 22.0 };
                    ink.ring((mid, y + 24.0), r, 5.0, g.part, g.hue);
                    let size = if text.0.len() > 3 { 10.0 } else { 12.5 };
                    ink.figure(text, size, mid, y + 24.0 - size * 0.71, 0.5);
                    let at = Rect::new(x, y + 49.0, w, 13.0);
                    ink.text(&g.name, name.semibold(), at, ink.strong());
                    let at = Rect::new(x, y + 61.0, w, 12.0);
                    ink.text(&note, Type::text(9.0).center(), at, ink.soft());
                }
                Style::Dials => {
                    let y = top + row * self.dial_height();
                    let r = self.dial_radius();
                    ink.dial((mid, y + r), r, g.part, g.hue);
                    let size = (r * 0.31).max(10.0);
                    ink.dial_figure(text, size, mid, y + r * 1.42);
                    let at = Rect::new(x, y + 2.0 * r + 3.0, w, 14.0);
                    let label = match note.as_str() {
                        "" | "rpm" => g.name.clone(),
                        n => format!("{}  {n}", g.name),
                    };
                    ink.text(&label, name, at, ink.strong());
                }
                _ => {
                    let y = top + row * 38.0;
                    ink.c
                        .fill_round_rect(Rect::new(x, y + 3.0, 3.0, 28.0), 1.5, ink.tone(g.hue));
                    let at = Rect::new(x + 9.0, y, w - 12.0, 13.0);
                    let label = match (note.as_str(), self.what) {
                        (n, What::System | What::Batteries | What::Disk) if !n.is_empty() => {
                            format!("{}  {n}", g.name)
                        }
                        _ => g.name.clone(),
                    };
                    ink.text(&label, Type::text(9.5), at, ink.soft());
                    ink.figure(text, 17.0, x + 9.0, y + 11.0, 0.0);
                }
            }
        }
    }

    /// A bar, as it is in this style.
    fn bar(&self, ink: &mut Ink<'_, '_>, r: Rect, g: &Gauge) {
        match self.style {
            Style::Blocks => ink.blocks(r.inset(0.0, -1.0), g.part, g.hue),
            _ => ink.bar(r, g.part, g.hue),
        }
    }

    fn dial_radius(&self) -> f32 {
        match self.grid().0 {
            1 | 2 => 40.0,
            _ => 32.0,
        }
    }

    fn dial_height(&self) -> f32 {
        2.0 * self.dial_radius() + 24.0
    }

    /// "P R O C E S S O R", nearly.
    fn caps(s: &str) -> String {
        let mut out = String::with_capacity(s.len() * 4);
        for c in s.to_uppercase().chars() {
            if !out.is_empty() {
                out.push('\u{200A}');
            }
            out.push(c);
        }
        out
    }

    /// A large figure over a thin line.
    fn draw_minimal(&self, ink: &mut Ink<'_, '_>) {
        let p = &self.page;
        let Some(g) = p.gauges.first() else { return };
        let label = Type::text(9.5).semibold();
        let at = Rect::new(PAD, 11.0, INNER, 13.0);
        ink.text(&Self::caps(&p.title), label, at, ink.tone(g.hue));
        let t = Type::text(9.5).right();
        ink.text(
            &p.sub,
            t,
            Rect::new(PAD + 80.0, 11.0, INNER - 80.0, 13.0),
            ink.soft(),
        );
        let line = Rect::new(PAD, 74.0, INNER, 8.0);
        if self.what == What::Network {
            let half = INNER / 2.0 + 6.0;
            for (i, (arrow, g)) in ["\u{2193}", "\u{2191}"].iter().zip(&p.gauges).enumerate() {
                let x = PAD + half * i as f32;
                let t = Type::text(16.0).semibold();
                ink.text(
                    arrow,
                    t,
                    Rect::new(x - 1.0, 35.0, 16.0, 24.0),
                    ink.tone(g.hue),
                );
                let text = (g.text.0.as_str(), g.text.1);
                ink.figure(text, 22.0, x + 15.0, 30.0, 0.0);
                let w = half - 12.0;
                ink.thread(Rect::new(x, line.y, w, line.h), g.part, g.hue);
            }
            return;
        }
        let text = (g.text.0.as_str(), g.text.1);
        ink.figure(text, 38.0, PAD - 2.0, 19.0, 0.0);
        ink.thread(line, g.part, g.hue);
        let mut facts: Vec<(String, String)> = p
            .facts
            .iter()
            .map(|(l, v)| (l.to_string(), v.clone()))
            .collect();
        if let Some(m) = p.gauges.get(1) {
            facts.insert(0, ("Memory".into(), format!("{}{}", m.text.0, m.text.1)));
        }
        let n = facts.len().min(3) as f32;
        for (i, (label, value)) in facts.iter().take(3).enumerate() {
            let y = 71.0 - (n - i as f32) * 14.0;
            let t = Type::text(10.5).semibold().right();
            let right = W - PAD;
            ink.text(
                value,
                t,
                Rect::new(right - 90.0, y, 90.0, 14.0),
                ink.strong(),
            );
            let w = ink.kit.measure(value, t) + 5.0;
            let at = Rect::new(right - w - 80.0, y + 0.5, 80.0, 14.0);
            ink.text(label, Type::text(9.0).right(), at, ink.soft());
        }
    }

    /// A name, a figure and a thin line for each.
    fn draw_threads(&self, ink: &mut Ink<'_, '_>, top: f32) {
        for (i, g) in self.page.gauges.iter().enumerate() {
            let y = top + i as f32 * 30.0;
            let t = Type::text(9.5).semibold();
            let name = match self.what {
                What::System | What::Disk => Self::caps(&g.name),
                _ => g.name.clone(),
            };
            let at = Rect::new(PAD, y + 1.0, INNER - 60.0, 15.0);
            ink.text(&name, t, at, ink.strong());
            let w = ink.kit.measure(&name, t) + 8.0;
            let at = Rect::new(PAD + w, y + 1.0, (INNER - w - 60.0).max(0.0), 15.0);
            ink.text(&g.note, Type::text(9.5), at, ink.soft());
            let text = (g.text.0.as_str(), g.text.1);
            ink.figure(text, 14.0, W - PAD, y - 2.0, 1.0);
            let line = Rect::new(PAD, y + 17.0, INNER, 6.0);
            ink.thread(line, g.part, g.hue);
        }
    }

    fn draw_pc(&self, ink: &mut Ink<'_, '_>) {
        for (i, (label, value)) in self.page.facts.iter().enumerate() {
            let y = 42.0 + i as f32 * 19.0;
            let at = Rect::new(PAD, y, 70.0, 16.0);
            ink.text(label, Type::text(10.5), at, ink.soft());
            let t = Type::text(11.0).semibold().right();
            let at = Rect::new(PAD + 66.0, y, INNER - 66.0, 16.0);
            ink.text(value, t, at, ink.strong());
        }
    }

    /// The card behind it. In a part of a frame the pane only, which is the same inside.
    fn pane(&self, c: &mut Canvas<'_>, r: Rect, part: bool) {
        const LIGHT: Color = Color::rgba(247, 249, 252, 0.90);
        if self.back == Back::Light {
            if part {
                let inside = r.inset(EDGE, EDGE);
                c.fill_rect(inside, black(0.30));
                return c.fill_rect(inside, LIGHT);
            }
            c.shadow(r, RADIUS, 3.0, 12.0, black(0.30));
            c.fill_round_rect(r, RADIUS, LIGHT);
            let edge = Color::rgba(255, 255, 255, 0.5);
            return c.stroke_round_rect(r.inset(0.5, 0.5), RADIUS - 0.5, edge, 1.0);
        }
        if !part || c.glass().is_some() {
            return card(c, r, RADIUS);
        }
        let inside = r.inset(EDGE, EDGE);
        // The shadow of the card, which is under all of it.
        c.fill_rect(inside, black(0.36));
        c.fill_rect(inside, Color::rgba(26, 28, 34, 0.86));
        let light = Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, 40.0);
        let lit = crow_theme::HIGHLIGHT;
        c.fill_round_rect_vgradient(light, RADIUS - 1.0, lit, lit.with_alpha(0.0));
    }
}

/// Adds to a history; whether its graph looks another way.
fn push(past: &mut HashMap<String, VecDeque<f32>>, key: &str, v: f32) -> bool {
    let q = match past.get_mut(key) {
        Some(q) => q,
        None => past.entry(key.to_string()).or_default(),
    };
    let same = q.len() >= ROOM && q.iter().all(|x| *x == v);
    while q.len() >= ROOM {
        q.pop_front();
    }
    q.push_back(v);
    !same
}

impl Gadget for Watch {
    fn size(&self) -> (f32, f32) {
        (W, self.height().round())
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (w, h) = self.size();
        let all = Rect::new(0.0, 0.0, w, h);
        if self.back.bare() {
            // Nearly nothing, but enough for the mouse to find the gadget anywhere on it.
            c.fill_rect(all, black(0.008));
        } else {
            self.pane(c, all, look.part);
        }
        let ink = &mut Ink {
            c,
            kit,
            back: self.back,
        };
        if self.what == What::Pc {
            self.header(ink);
            return self.draw_pc(ink);
        }
        if self.what.several() {
            self.header(ink);
            return self.draw_several(ink);
        }
        match self.style {
            Style::Graph => {
                self.header(ink);
                self.draw_graph(ink);
            }
            Style::Bars | Style::Blocks => {
                self.header(ink);
                self.draw_bars(ink);
            }
            Style::Minimal => self.draw_minimal(ink),
            Style::Rings => self.draw_round(ink, false),
            Style::Dials => self.draw_round(ink, true),
            Style::Numbers => self.draw_numbers(ink),
        }
    }

    fn part(&self) -> Option<Rect> {
        let (w, h) = self.size();
        Some(Rect::new(0.0, 0.0, w, h).inset(EDGE, EDGE))
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        // What others know already.
        let now = cx.shared.live.now();
        if *now != Now::default() {
            self.page = self.page_of(&now);
        }
        self.subscribe(cx);
    }

    fn fresh(&mut self, cx: &mut Cx<'_>, now: &Now) {
        let before = core::mem::take(&mut self.page);
        self.page = self.page_of(now);
        let changed = self.remember(now);
        if self.what == What::Network && self.style != Style::Graph {
            // A full ring is the most there was, which is slowly forgotten.
            let n = self.net(now).unwrap_or_default();
            self.peak = (self.peak * 0.98).max(n.down).max(n.up);
        }
        cx.redraw_part |= changed || self.page != before;
        self.last = now.clone();
    }

    fn grab(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>, _x: f32, _y: f32) -> Grab {
        Grab::Move
    }

    fn click(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>) {
        let (program, args) = self.what.more();
        let there = std::env::current_exe()
            .ok()
            .and_then(|e| Some(e.parent()?.join(program)))
            .filter(|e| e.is_file());
        if let Some(t) = there
            && let Err(e) = crow_win32::shell::run(&t.to_string_lossy(), args)
        {
            eprintln!("{program} not opened: {e}");
        }
    }

    fn double_click(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>) {
        // The first click opened it.
    }

    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        let mut v = Vec::new();
        let styles = self.what.styles();
        if styles.len() > 1 {
            let of = |(i, s): (usize, &(Style, &str, &str))| {
                let on = self.style == s.0;
                styles.contains(&s.0).then(|| choice(M_STYLE + i, s.2, on))
            };
            let all = STYLES.iter().enumerate().filter_map(of).collect();
            v.push(submenu('\u{E771}', "Style", all));
        }
        let mut hues = vec![choice(M_HUE, "Its own", self.hue.is_none())];
        hues.extend(
            Hue::ALL
                .iter()
                .enumerate()
                .map(|(i, h)| choice(M_HUE + 1 + i, h.2, self.hue == Some(h.0))),
        );
        v.push(submenu('\u{E790}', "Color", hues));
        let parts = self.what.parts().iter().enumerate();
        let parts: Vec<Entry> = parts
            .map(|(i, p)| choice(M_SHOW + i, p.1, self.shows(p.0)))
            .collect();
        if !parts.is_empty() {
            v.push(submenu('\u{E7B3}', "Show", parts));
        }
        let (offered, picks) = self.picks();
        self.offered.replace(offered);
        if let Some((label, entries)) = picks {
            v.push(submenu('\u{E762}', label, entries));
        }
        if self.what == What::Programs {
            let by = SORTS.iter().enumerate();
            let by = by.map(|(i, s)| choice(M_SORT + i, s.1, self.sort == i));
            v.push(submenu('\u{E8CB}', "By", by.collect()));
            let many = COUNTS.iter().enumerate();
            let many = many.map(|(i, n)| choice(M_COUNT + i, &n.to_string(), self.count == *n));
            v.push(submenu('\u{E8FD}', "How many", many.collect()));
        }
        if !matches!(self.what, What::Batteries | What::Pc) {
            let often = EVERY.iter().enumerate();
            let often = often.map(|(i, e)| choice(M_EVERY + i, e.1, self.every == e.0));
            v.push(submenu('\u{E823}', "How often", often.collect()));
        }
        let backs = Back::ALL.iter().enumerate();
        let backs = backs.map(|(i, b)| choice(M_BACK + i, b.2, self.back == b.0));
        v.push(submenu('\u{E91B}', "Background", backs.collect()));
        v
    }

    fn pick(&mut self, cx: &mut Cx<'_>, id: usize) {
        match id {
            M_HUE => cx.opts.remove("color"),
            id if id >= M_PICK => {
                let Some(one) = self.offered.borrow().get(id - M_PICK).cloned() else {
                    return;
                };
                self.choose(cx, &one);
            }
            id if id >= M_COUNT => {
                let Some(n) = COUNTS.get(id - M_COUNT) else {
                    return;
                };
                cx.opts.set("count", n.to_string());
            }
            id if id >= M_SORT => {
                let Some(s) = SORTS.get(id - M_SORT) else {
                    return;
                };
                cx.opts.set("by", s.0);
            }
            id if id >= M_BACK => {
                let Some(b) = Back::ALL.get(id - M_BACK) else {
                    return;
                };
                cx.opts.set("back", b.1);
            }
            id if id >= M_SHOW => {
                let Some(part) = self.what.parts().get(id - M_SHOW) else {
                    return;
                };
                let on = |k: &str| self.shows(k) != (k == part.0);
                let all = self.what.parts().iter().map(|p| p.0);
                let shown: Vec<&str> = all.filter(|k| on(k)).collect();
                cx.opts.set("show", shown.join("|"));
            }
            id if id >= M_EVERY => {
                let Some(e) = EVERY.get(id - M_EVERY) else {
                    return;
                };
                cx.opts.set("every", (e.0 / 1000).to_string());
            }
            id if id > M_HUE => {
                let Some(h) = Hue::ALL.get(id - M_HUE - 1) else {
                    return;
                };
                cx.opts.set("color", h.1);
            }
            id => {
                let Some(s) = STYLES.get(id - M_STYLE) else {
                    return;
                };
                cx.opts.set("style", s.1);
            }
        }
        self.read(cx.opts);
        cx.save = true;
        cx.redraw = true;
        self.subscribe(cx);
    }

    fn show_sample(&mut self, _kit: &Kit) {
        let now = sample();
        for i in 0..ROOM {
            let wave = |at: f32, by: f32, seed: f32| {
                let t = i as f32;
                let w = (t * 0.17 + seed).sin() * 0.45 + (t * 0.43 + seed * 2.0).sin() * 0.3;
                // As uneven as life.
                let mut n = std::hash::DefaultHasher::new();
                (i, seed.to_bits()).hash(&mut n);
                let n = n.finish() & 0xFF;
                let rough = (n as f32 / 255.0 - 0.5) * 0.7;
                (at + by * (w + rough)).clamp(0.01, 1.0)
            };
            let mut put = |key: &str, v: f32| {
                push(&mut self.past, key, v);
            };
            put("cpu", wave(0.26, 0.20, 1.0));
            put("gpu", wave(0.62, 0.26, 2.2));
            put("memory", wave(0.42, 0.03, 0.4));
            put("disk", 0.68);
            put("down", wave(0.45, 0.45, 3.0) * 20.0e6);
            put("up", wave(0.2, 0.2, 5.0) * 12.0e6);
            for (n, d) in now.disks.iter().enumerate() {
                put(&d.letter.to_string(), wave(0.25, 0.25, n as f32 * 1.7));
            }
            // Their names are also those of other gauges.
            let sensors = match self.what {
                What::Sensors => Self::sensors(&now),
                _ => Vec::new(),
            };
            for (n, (id, g)) in sensors.into_iter().enumerate() {
                put(&id, g.part * wave(0.9, 0.12, n as f32));
            }
        }
        if let Some(q) = self.past.get_mut("cpu") {
            q.pop_back();
            q.push_back(0.23);
        }
        self.peak = 20.0e6;
        self.page = self.page_of(&now);
        self.last = now;
    }
}

impl Watch {
    /// What can be chosen from, and the menu for it.
    fn picks(&self) -> (Vec<String>, Option<(&'static str, Vec<Entry>)>) {
        let now = &self.last;
        let (label, all): (&str, Vec<(String, String)>) = match self.what {
            What::Disk | What::System => {
                let name = |d: &Disk| match d.label.as_str() {
                    "" => format!("{}:", d.letter),
                    l => format!("{}: {l}", d.letter),
                };
                let all = now.disks.iter();
                let all = all.map(|d| (d.letter.to_string(), name(d))).collect();
                ("Drives", all)
            }
            What::Network => {
                let mut all = vec![(String::new(), "All of them".to_string())];
                all.extend(now.nets.iter().map(|n| (n.name.clone(), n.name.clone())));
                ("Adapter", all)
            }
            What::Sensors => {
                let all = Self::sensors(now).into_iter();
                let all = all.map(|(id, g)| {
                    let text = format!("{}  ({}{})", g.name, g.text.0, g.text.1);
                    (id, text)
                });
                ("Sensors", all.collect())
            }
            _ => return (Vec::new(), None),
        };
        if all.is_empty() {
            return (Vec::new(), None);
        }
        let shown: Vec<&str> = self.page.gauges.iter().map(|g| g.key.as_str()).collect();
        let on = |id: &String| match self.what {
            What::Network if id.is_empty() => self.chosen.is_empty(),
            What::System if self.chosen.is_empty() => all.first().is_some_and(|a| a.0 == *id),
            What::Network | What::System => self.chosen.contains(id),
            _ => shown.contains(&id.as_str()),
        };
        let entries = all
            .iter()
            .enumerate()
            .map(|(i, (id, name))| choice(M_PICK + i, name, on(id)))
            .collect();
        (
            all.into_iter().map(|a| a.0).collect(),
            Some((label, entries)),
        )
    }

    /// One of [`Watch::picks`] was clicked.
    fn choose(&self, cx: &mut Cx<'_>, one: &str) {
        let mut v = match self.what {
            // One of them only.
            What::Network | What::System => {
                cx.opts.set("chosen", one);
                return;
            }
            _ => self
                .page
                .gauges
                .iter()
                .map(|g| g.key.clone())
                .collect::<Vec<_>>(),
        };
        match v.iter().position(|x| x == one) {
            Some(i) => {
                v.remove(i);
            }
            None => v.push(one.to_string()),
        }
        cx.opts.set("chosen", v.join("|"));
    }
}

/// Made-up figures, for the gallery and pictures.
pub fn sample() -> Now {
    const GB: u64 = 1 << 30;
    let disk = |letter, label: &str, free: u64, all: u64, busy: f32, celsius| Disk {
        letter,
        label: label.into(),
        read: f64::from(busy) * 9.0e6,
        written: f64::from(busy) * 2.0e6,
        busy,
        space: Some((free * GB, all * GB)),
        celsius,
    };
    let heat = |id: &str, name: &str, celsius| live::Heat {
        id: id.into(),
        name: name.into(),
        celsius,
    };
    let fan = |id: &str, name: &str, rpm| Turn {
        id: format!("fan:{id}"),
        name: name.into(),
        rpm,
        percent: None,
    };
    let program = |name: &str, cpu, memory: u64, gpu| Program {
        name: name.into(),
        path: name.into(),
        cpu,
        memory: memory << 20,
        gpu,
        disk: 1.0e6 * f64::from(cpu),
    };
    let device = |name: &str, kind, percent, charging| Info {
        name: name.into(),
        kind,
        battery: Some(Battery {
            percent,
            roughly: false,
            charging,
        }),
        ..Default::default()
    };
    use crow_peripherals::Kind;
    Now {
        cpu: Some(23.0),
        cores: [46, 8, 62, 12, 31, 5, 18, 3, 74, 10, 22, 6, 38, 4, 15, 9u8]
            .map(f32::from)
            .to_vec(),
        mhz: Some(5240.0),
        cpu_watts: Some(62.0),
        memory: Some(Memory {
            used: 27 * GB + GB / 10,
            total: 63 * GB + GB * 7 / 10,
            cached: 21 * GB,
            committed: 41 * GB,
            limit: 92 * GB,
        }),
        gpu: Some(Card {
            name: "NVIDIA GeForce RTX 4090".into(),
            load: Some(64.0),
            used: Some(9 * GB + GB / 5),
            total: 24 * GB,
            celsius: Some(58.0),
            rpm: Some(1240),
            power: Some(57.0),
            watts: Some(285.0),
            mhz: Some(2610.0),
            memory_mhz: Some(10_501.0),
        }),
        disks: vec![
            disk('C', "", 606, 1863, 4.0, Some(41.0)),
            disk('D', "Archive", 2034, 5589, 0.0, None),
            disk('G', "Games", 98, 931, 11.0, Some(46.0)),
        ],
        nets: vec![Net {
            name: "Ethernet".into(),
            down: 12.4 * 1024.0 * 1024.0,
            up: 1.16 * 1024.0 * 1024.0,
            received: 17 * GB,
            sent: 2 * GB,
            speed: 2_500_000_000,
            ip: Some("192.168.1.24".into()),
        }],
        today: Some((5 * GB + GB / 3, GB)),
        ping: Some(Some(0.7)),
        heat: vec![
            heat(live::CPU_HEAT, "Processor", 54.0),
            heat("board:1", "Chipset", 49.0),
            heat("board:2", "VRM MOS", 44.0),
        ],
        fans: vec![
            fan("1", "CPU fan", 1120),
            fan("2", "System fan 1", 840),
            fan("3", "System fan 2", 0),
        ],
        programs: vec![
            program("Blender", 14.2, 6200, 61.0),
            program("Firefox", 3.6, 2900, 4.0),
            program("Steam", 1.1, 740, 1.0),
            program("CrowShell", 0.4, 52, 0.4),
            program("Discord", 0.3, 610, 0.6),
            program("Audio Service", 0.1, 38, 0.0),
        ],
        batteries: Some(vec![
            device("G Pro X Superlight", Kind::Mouse, 78, false),
            device("AK820 Pro", Kind::Keyboard, 31, false),
            device("Headset", Kind::Headset, 92, true),
        ]),
        pc: Pc {
            name: "CROW-PC".into(),
            windows: "Windows 11 Pro 25H2".into(),
            cpu: "Ryzen 7 9800X3D".into(),
            gpu: "RTX 4090".into(),
            board: "X870E AORUS PRO ICE".into(),
        },
        uptime: 2 * 86_400 + 5 * 3600,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_read_well() {
        assert_eq!(rate_text(0.0, false), "0 KB/s");
        assert_eq!(rate_text(340.0 * 1024.0, false), "340 KB/s");
        assert_eq!(rate_text(12.4 * 1024.0 * 1024.0, false), "12.4 MB/s");
        assert_eq!(rate_text(1_250_000.0, true), "10.0 Mb/s");
        assert_eq!(rate_text(999.9 * 1024.0, false), "0.98 MB/s");
    }

    #[test]
    fn graphs_have_round_tops() {
        assert_eq!(round_up(0.0), 102_400.0);
        assert_eq!(round_up(110_000.0), 204_800.0);
        assert_eq!(round_up(600.0 * 1024.0), 1024.0 * 1024.0);
        assert!(round_up(13.0e6) >= 13.0e6);
    }

    #[test]
    fn times_read_well() {
        assert_eq!(time_text(240), "4 min");
        assert_eq!(time_text(3600 * 5 + 60), "5 h 1 min");
        assert_eq!(time_text(86_400 * 3 + 7200), "3 days 2 h");
    }

    #[test]
    fn what_is_not_shown_is_not_read() {
        let mut o = Opts::default();
        let all = Watch::new(What::Cpu, &o).want().bits;
        assert!(all & bits::HEAT != 0 && all & bits::CPU_POWER != 0);
        o.set("show", "clock");
        o.set("every", "5");
        let w = Watch::new(What::Cpu, &o).want();
        assert_eq!(w.bits, bits::CPU | bits::PC | bits::CLOCK);
        assert_eq!(w.every_ms, 5000);
    }

    #[test]
    fn sizes_stay_while_figures_come() {
        for what in [What::Cpu, What::Gpu, What::Memory, What::Network] {
            let mut w = Watch::new(what, &Opts::default());
            let before = w.size();
            w.page = w.page_of(&sample());
            assert_eq!(w.size(), before, "{what:?}");
        }
    }

    #[test]
    fn all_styles_have_a_size() {
        for what in [What::Disk, What::System, What::Sensors, What::Batteries] {
            for s in what.styles() {
                let mut w = Watch::new(what, &Opts::default());
                w.style = *s;
                w.page = w.page_of(&sample());
                assert!(w.size().1 > 50.0, "{what:?} {s:?}");
                assert_eq!(w.size().0, W);
            }
        }
    }

    /// A frame of which only a part is drawn again looks like one that is drawn whole.
    #[test]
    fn parts_of_frames_match_whole_ones() {
        let _com = crow_win32::com::init_sta().unwrap();
        let kit = Kit::new().unwrap();
        let mut later = sample();
        later.cpu = Some(97.0);
        later.mhz = Some(5400.0);
        later.heat[0].celsius = 81.0;
        let g = later.gpu.as_mut().unwrap();
        (g.load, g.used, g.celsius) = (Some(3.0), Some(20 << 30), Some(88.0));
        later.memory.as_mut().unwrap().used = 60 << 30;
        later.nets[0].down = 300.0e6;
        later.nets[0].up = 250.0e6;
        for d in &mut later.disks {
            d.space = d.space.map(|(_, all)| (all / 50, all));
        }
        later.batteries.as_mut().unwrap()[0].battery = None;
        for what in [
            What::Cpu,
            What::Gpu,
            What::Memory,
            What::Disk,
            What::Network,
            What::System,
            What::Sensors,
            What::Programs,
            What::Pc,
        ] {
            for style in what.styles() {
                for back in Back::ALL {
                    let mut o = Opts::default();
                    let key = STYLES.iter().find(|s| s.0 == *style).unwrap().1;
                    o.set("style", key);
                    o.set("back", back.1);
                    let mut w = Watch::new(what, &o);
                    w.show_sample(&kit);
                    let (wide, tall) = w.size();
                    let mut b = Watch::new(what, &o);
                    b.show_sample(&kit);
                    b.page = b.page_of(&later);
                    assert_eq!(b.size(), w.size());
                    let part = b.part().unwrap();
                    let part_look = Look {
                        part: true,
                        ..Default::default()
                    };
                    let picture = |f: &dyn Fn(&mut Canvas<'_>)| {
                        let (w, h) = (wide as u32, tall as u32);
                        kit.r.pixels(w, h, 96, f).unwrap().data
                    };
                    let whole = picture(&|c| b.draw(c, &kit, Look::default()));
                    let parts = picture(&|c| {
                        w.draw(c, &kit, Look::default());
                        c.clip(part, |c| {
                            c.clear(Color::TRANSPARENT);
                            b.draw(c, &kit, part_look);
                        });
                    });
                    let most = whole.iter().zip(&parts).map(|(a, b)| a.abs_diff(*b)).max();
                    assert!(most.unwrap() <= 2, "{what:?} {style:?} {back:?}: {most:?}");
                }
            }
        }
    }
}
