//! The numbers on the dock: the PC card's (how busy the processor, the memory and so on are,
//! `dock.pc_info` and `bar.meters`) and the network's speed. They are read every 1, 2 or 5
//! seconds while one of them is on, but not while no dock can be seen: an app fills the
//! screen, or the display is off.

use std::collections::{HashMap, VecDeque};

use crow_config::bar::{Card, Meter, MeterLook};
use crow_render::{Canvas, Color, Rect};
use crow_win32::power::DisplayWatch;
use crow_win32::{Win, perflib};

use crate::App;
use crate::dock::{Dock, utf16};
use crate::theme::*;

/// A line of the PC card where the dock stands upright.
const MINI_H: f32 = 15.0;
/// Readings a graph shows.
const TRAIL: usize = 24;
/// The graph on the network's speed.
const SPEED_GRAPH_W: f32 = 44.0;
const ARROW_W: f32 = 13.0;

const BLUE: Color = Color::rgba(100, 210, 255, 1.0);

/// What was read last, besides what the PC card always had ([`Dock::pc`]).
#[derive(Default)]
pub struct Readings {
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    /// Video memory in use, percent.
    pub vram: Option<f32>,
    /// How busy the busiest disk is, percent.
    pub disk: Option<f32>,
    /// Turns in a minute.
    pub gpu_fan: Option<f32>,
    /// Bytes per second, received and sent.
    pub speed: (f64, f64),
    /// The last values, for graphs.
    trails: HashMap<Meter, VecDeque<f32>>,
    speeds: VecDeque<f32>,
}

/// What reads them.
#[derive(Default)]
pub struct Numbers {
    /// How often the timer goes off now.
    every: Option<u32>,
    net: Option<perflib::NetLoad>,
    /// The network's speed as the PC card's counters had it.
    pub counted: Option<(f64, f64)>,
    disk: Option<crow_win32::disks::Load>,
    /// Video memory there is.
    vram: Option<u64>,
    watch: Option<DisplayWatch>,
    /// The display is off.
    pub dark: bool,
    /// The timer was stopped while nobody could see them ([`App::numbers_back`]).
    resting: bool,
}

/// One number of the PC card.
struct Gauge {
    meter: Meter,
    label: &'static str,
    /// Where there is less room.
    short: &'static str,
    value: Option<f32>,
    /// How full its bar is, 0 to 1.
    full: f32,
    text: String,
    color: Color,
    /// Too much of it.
    hot: bool,
}

fn push(q: &mut VecDeque<f32>, v: f32) {
    if q.len() == TRAIL {
        q.pop_front();
    }
    q.push_back(v);
}

/// "1.2 MB/s", or in bits "9.6 Mb/s". `short`: "1.2 M".
pub fn rate(bytes: f64, bits: bool, short: bool) -> String {
    let (n, base, b) = match bits {
        true => (bytes * 8.0, 1000.0, "b"),
        false => (bytes, 1024.0, "B"),
    };
    let mut n = n / base;
    let mut unit = 'K';
    for next in ['M', 'G', 'T'] {
        if n < 999.5 {
            break;
        }
        n /= base;
        unit = next;
    }
    // "100" of them takes no more room than "99.9".
    let n = match unit {
        'K' => format!("{n:.0}"),
        _ if n < 99.95 => format!("{n:.1}"),
        _ => format!("{n:.0}"),
    };
    match short {
        true => format!("{n} {unit}"),
        false => format!("{n} {unit}{b}/s"),
    }
}

/// A line of values from the left, the newest at the right end.
fn graph(c: &mut Canvas<'_>, r: Rect, values: &VecDeque<f32>, max: f32, color: Color) {
    c.fill_rect(
        Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0),
        color.with_alpha(0.25),
    );
    if max <= 0.0 {
        return;
    }
    let step = r.w / (TRAIL - 1) as f32;
    let x0 = r.right() - step * values.len().saturating_sub(1) as f32;
    let y = |v: f32| r.bottom() - 1.0 - (v / max).clamp(0.0, 1.0) * (r.h - 2.0);
    let points = values.iter().enumerate();
    let mut points: Vec<(f32, f32)> = points.map(|(i, v)| (x0 + i as f32 * step, y(*v))).collect();
    let Some((first, last)) = points.first().copied().zip(points.last().copied()) else {
        return;
    };
    // Two shapes: a hundred small ones leave Direct2D with megabytes.
    c.polyline(&points, color, 1.4);
    points.extend([(last.0, r.bottom()), (first.0, r.bottom())]);
    c.fill_polygon(&points, color.with_alpha(0.14));
}

impl Dock {
    fn gauge(&self, meter: Meter) -> Option<Gauge> {
        let (cpu, ram, gpu) = self.pc?;
        let m = &self.readings;
        enum Of {
            Percent,
            Degrees,
            Turns,
        }
        use Of::*;
        let (label, short, value, color, of) = match meter {
            Meter::Cpu => ("CPU", "CPU", Some(cpu), ACCENT, Percent),
            Meter::Ram => ("RAM", "RAM", Some(ram), GREEN, Percent),
            Meter::Gpu => ("GPU", "GPU", gpu, AMBER, Percent),
            Meter::Vram => ("VRAM", "Vram", m.vram, PURPLE, Percent),
            Meter::Disk => ("Disk", "Disk", m.disk, BLUE, Percent),
            Meter::Temp => {
                let (t, label) = self.pc_temp?;
                (label, "Temp", Some(t), GREEN, Degrees)
            }
            Meter::CpuTemp => ("CPU °C", "CPU°", m.cpu_temp, GREEN, Degrees),
            Meter::GpuTemp => ("GPU °C", "GPU°", m.gpu_temp, GREEN, Degrees),
            Meter::GpuFan => ("GPU fan", "Fan", m.gpu_fan, BLUE, Turns),
        };
        let v = value.unwrap_or(0.0);
        // Temperatures: green below 70 °C, amber to 85, red above.
        let color = match of {
            Degrees if v >= 85.0 => RED,
            Degrees if v >= 70.0 => AMBER,
            Percent if v > 90.0 => RED,
            _ => color,
        };
        Some(Gauge {
            meter,
            label,
            short,
            value,
            full: match of {
                Turns => v / 3000.0,
                _ => v / 100.0,
            },
            text: match (value, &of) {
                (None, _) => "—".into(),
                (_, Percent) => format!("{v:.0}%"),
                (_, Degrees) => format!("{v:.0}°"),
                (_, Turns) => format!("{v:.0}"),
            },
            color,
            hot: match of {
                Percent => v >= 90.0,
                Degrees => v >= 85.0,
                Turns => false,
            },
        })
    }

    fn gauges(&self) -> Vec<Gauge> {
        let all = self.bar.meters.iter();
        all.filter_map(|m| self.gauge(*m)).collect()
    }

    /// How long the PC card is; 0 without one.
    pub fn pc_len(&self, upright: bool) -> f32 {
        let count = match self.pc {
            None => 0,
            Some(_) => (self.bar.meters.iter())
                .filter(|m| **m != Meter::Temp || self.pc_temp.is_some())
                .count(),
        };
        let n = count as f32;
        match (self.bar.meter_look, count) {
            (_, 0) => 0.0,
            _ if upright => n * MINI_H + 8.0,
            (MeterLook::Bars, 3) => 168.0,
            (MeterLook::Bars, 4) => 222.0,
            (MeterLook::Bars, _) => 16.0 + n * 52.0,
            (MeterLook::Text, _) => {
                let columns = count.div_ceil(2) as f32;
                20.0 + columns * 66.0 + (columns - 1.0) * 12.0
            }
            (MeterLook::Graphs, _) => 16.0 + n * 62.0 + (n - 1.0) * 10.0,
        }
    }

    /// The PC card in `pc`, with its background drawn.
    pub fn draw_pc(&self, c: &mut Canvas<'_>, pc: Rect, upright: bool) {
        let st = &self.styles;
        let gauges = self.gauges();
        let count = gauges.len();
        for (i, g) in gauges.into_iter().enumerate() {
            let (label, text) = (utf16(g.label), utf16(&g.text));
            let alarm = if g.hot { RED } else { TEXT };
            if upright {
                let y = pc.y + 4.0 + i as f32 * MINI_H;
                let row = Rect::new(pc.x + 8.0, y, pc.w - 16.0, MINI_H);
                c.text(&utf16(g.short), &st.mini, row, MUTED);
                c.text(&text, &st.mini_value, row, alarm);
                continue;
            }
            match self.bar.meter_look {
                MeterLook::Bars => {
                    let cw = (pc.w - 16.0) / count as f32;
                    let x = pc.x + 8.0 + i as f32 * cw;
                    let value = Rect::new(x, pc.y + 4.0, cw, 18.0);
                    c.text(&text, &st.pc_value, value, TEXT);
                    let name = Rect::new(x, pc.y + 20.0, cw, 12.0);
                    c.text(&label, &st.date, name, MUTED);
                    let bar = Rect::new(x + 8.0, pc.y + 33.0, cw - 16.0, 2.5);
                    c.fill_round_rect(bar, 1.25, BORDER);
                    if g.value.is_some() {
                        let full = bar.w * g.full.clamp(0.0, 1.0);
                        c.fill_round_rect(Rect::new(bar.x, bar.y, full, bar.h), 1.25, g.color);
                    }
                }
                MeterLook::Text => {
                    // In two rows; the one of an odd number that is left is in the middle.
                    let alone = count % 2 == 1 && i + 1 == count;
                    let x = pc.x + 10.0 + (i / 2) as f32 * 78.0;
                    let y = match (alone, i % 2) {
                        (true, _) => pc.y + (pc.h - 16.0) / 2.0,
                        (_, 0) => pc.y + 3.0,
                        _ => pc.bottom() - 19.0,
                    };
                    let row = Rect::new(x, y, 66.0, 16.0);
                    c.text(&label, &st.card_sub, row, MUTED);
                    c.text(&text, &st.number, row, alarm);
                }
                MeterLook::Graphs => {
                    let x = pc.x + 8.0 + i as f32 * 72.0;
                    let row = Rect::new(x, pc.y + 3.0, 62.0, 14.0);
                    c.text(&label, &st.mini, row, MUTED);
                    c.text(&text, &st.mini_value, row, alarm);
                    let at = Rect::new(x, pc.y + 18.0, 62.0, pc.h - 23.0);
                    let none = VecDeque::new();
                    let trail = self.readings.trails.get(&g.meter).unwrap_or(&none);
                    graph(c, at, trail, 1.0, g.color);
                }
            }
        }
    }

    /// How long the network's speed is: the same whatever it is.
    pub fn speed_len(&self, upright: bool) -> f32 {
        if upright {
            return 2.0 * MINI_H + 6.0;
        }
        let widest = match self.bar.bits {
            true => "88.8 Mb/s",
            false => "88.8 MB/s",
        };
        let text = self.renderer.measure(&utf16(widest), &self.styles.number);
        let graph = match self.bar.speed_graph {
            true => SPEED_GRAPH_W + 8.0,
            false => 0.0,
        };
        (10.0 + graph + ARROW_W + 3.0 + text + 11.0).ceil()
    }

    /// The network's speed in `r`, with its background drawn.
    pub fn draw_speed(&self, c: &mut Canvas<'_>, r: Rect, upright: bool) {
        let st = &self.styles;
        let (down, up) = self.readings.speed;
        let mut left = r.x + 9.0;
        if self.bar.speed_graph && !upright {
            let at = Rect::new(left, r.y + 6.0, SPEED_GRAPH_W, r.h - 12.0);
            let most = self.readings.speeds.iter().copied().fold(0.0, f32::max);
            // What is next to nothing is drawn as such.
            graph(
                c,
                at,
                &self.readings.speeds,
                most.max(64.0 * 1024.0),
                ACCENT,
            );
            left = at.right() + 8.0;
        }
        for (i, (arrow, v)) in [("\u{E74A}", up), ("\u{E74B}", down)]
            .into_iter()
            .enumerate()
        {
            let moves = v >= 512.0;
            let color = if moves { TEXT } else { MUTED };
            let (row, style) = if upright {
                let y = r.y + 3.0 + i as f32 * MINI_H;
                let row = Rect::new(r.x + 6.0, y, r.w - 12.0, MINI_H);
                (row, &st.mini_value)
            } else {
                let y = r.y + 3.0 + i as f32 * 16.0;
                (
                    Rect::new(left, y, r.right() - 10.0 - left, 16.0),
                    &st.number,
                )
            };
            let at = Rect::new(row.x, row.y, ARROW_W, row.h);
            c.text(
                &utf16(arrow),
                &st.arrow,
                at,
                if moves { ACCENT } else { FAINT },
            );
            let text = rate(v, self.bar.bits, upright);
            c.text(&utf16(&text), style, row, color);
        }
    }

    pub fn speed_tooltip(&self) -> String {
        let (down, up) = self.readings.speed;
        let of = |v| rate(v, self.bar.bits, false);
        format!(
            "{} down, {} up  ·  click for the network's settings",
            of(down),
            of(up)
        )
    }

    /// What the numbers read, to see whether they changed.
    fn said(&self) -> Vec<String> {
        let (down, up) = self.readings.speed;
        let speeds = [down, up].map(|v| rate(v, self.bar.bits, false));
        let gauges = self.gauges().into_iter().map(|g| g.text);
        gauges.chain(speeds).collect()
    }
}

/// The processor's temperature as a program that reads it (HWiNFO, Core Temp ...) says.
fn told_cpu_temp() -> Option<f32> {
    let all = crow_win32::hw::shared::read_all();
    let degrees = all.iter().filter(|r| r.unit.contains('C'));
    let named = degrees.filter_map(|r| {
        let name = r.name.to_lowercase();
        let rank = [
            "tctl",
            "cpu package",
            "cpu temp",
            "core temp",
            "cpu",
            "core",
        ]
        .iter()
        .position(|w| name.contains(w))?;
        let likely = (5.0..125.0).contains(&r.value) && !name.contains("gpu");
        likely.then_some((rank, r.value as f32))
    });
    named.min_by_key(|n| n.0).map(|n| n.1)
}

impl App {
    fn wants(&self, meter: Meter) -> bool {
        self.settings.pc_info && self.settings.bar.meters.contains(&meter)
    }

    fn shows_speed(&self) -> bool {
        self.settings.bar.cards.shows(Card::Speed)
    }

    /// Starts or stops reading, by the settings.
    pub(crate) fn apply_numbers(&mut self, win: Win) {
        let pc = self.settings.pc_info;
        if !self.shows_speed() {
            self.numbers.net = None;
            self.dock.readings.speed = (0.0, 0.0);
            self.dock.readings.speeds.clear();
        }
        if !self.wants(Meter::Disk) {
            self.numbers.disk = None;
        }
        if !pc || self.settings.bar.meter_look != MeterLook::Graphs {
            self.dock.readings.trails.clear();
        }
        if !pc && !self.shows_speed() {
            win.kill_timer(crate::TIMER_PC);
            self.numbers = Numbers::default();
            return;
        }
        let every = u32::from(self.settings.bar.seconds) * 1000;
        if self.numbers.every != Some(every) {
            self.numbers.every = Some(every);
            // The PC card's own first time is sooner.
            if !pc || self.pc_counters.is_some() {
                win.set_timer(crate::TIMER_PC, every);
            }
            self.read_numbers(win, None);
        }
        if self.numbers.watch.is_none() && self.measure.is_none() {
            self.numbers.watch = DisplayWatch::start(win).ok();
        }
    }

    /// The network changed: its speed may be another adapter's.
    pub(crate) fn look_for_adapters(&mut self) {
        if let Some(c) = &mut self.pc_counters {
            c.network_changed();
        }
        if let Some(n) = &mut self.numbers.net {
            n.network_changed();
        }
    }

    /// The timer went off.
    pub(crate) fn numbers_due(&mut self, win: Win) {
        let pc = self.settings.pc_info;
        if pc && self.pc_counters.is_none() {
            // From now on.
            win.set_timer(crate::TIMER_PC, self.numbers.every.unwrap_or(crate::PC_MS));
        }
        let unseen = self.numbers.dark || !self.dock_seen();
        if unseen && !self.monitor_open {
            // Not woken for them while a game fills the screen: they rest until a dock
            // can be seen again.
            win.kill_timer(crate::TIMER_PC);
            self.numbers.resting = true;
            return;
        }
        if std::mem::take(&mut self.numbers.resting) {
            win.set_timer(crate::TIMER_PC, self.numbers.every.unwrap_or(crate::PC_MS));
        }
        let before = self.reads_more().then(|| self.dock.said());
        if pc {
            self.sample_pc(win);
        }
        self.read_numbers(win, before);
    }

    /// A dock can be seen again, or the system monitor opened: the numbers go on if they
    /// rested.
    pub(crate) fn numbers_back(&mut self, win: Win) {
        let on = self.settings.pc_info || self.shows_speed();
        if self.numbers.resting && on && (!self.numbers.dark || self.monitor_open) {
            self.numbers_due(win);
        }
    }

    /// The speed is read, or of the PC what its card didn't always have.
    fn reads_more(&self) -> bool {
        let usual = [Meter::Cpu, Meter::Ram, Meter::Gpu, Meter::Temp];
        let bar = &self.settings.bar;
        let more = bar.meters.iter().any(|m| !usual.contains(m));
        self.shows_speed()
            || (self.settings.pc_info && (more || bar.meter_look == MeterLook::Graphs))
    }

    /// Reads what the PC card didn't always have. `before` is what the dock said.
    fn read_numbers(&mut self, win: Win, before: Option<Vec<String>>) {
        if !self.reads_more() {
            return;
        }
        let graphs = self.settings.pc_info && self.settings.bar.meter_look == MeterLook::Graphs;
        if self.wants(Meter::CpuTemp) {
            self.dock.readings.cpu_temp = self.pc_hist.cpu_temp.or_else(told_cpu_temp);
        }
        if self.wants(Meter::GpuTemp) {
            self.dock.readings.gpu_temp = self.gpu.as_ref().and_then(|g| g.celsius());
        }
        if self.wants(Meter::GpuFan) {
            let fan = self.gpu.as_ref().and_then(|g| g.fan());
            self.dock.readings.gpu_fan = fan.map(|n| n as f32);
        }
        if self.wants(Meter::Vram) {
            let total = *self.numbers.vram.get_or_insert_with(|| {
                let cards = crow_win32::sysinfo::gpus();
                cards.iter().map(|g| g.vram).max().unwrap_or(0)
            });
            let used = self.pc_counters.as_mut().and_then(|c| c.vram());
            self.dock.readings.vram = used
                .filter(|_| total > 0)
                .map(|u| (u as f32 / total as f32 * 100.0).min(100.0));
        }
        if self.wants(Meter::Disk) {
            let disk = self.numbers.disk.get_or_insert_default();
            self.dock.readings.disk = disk.sample().or(self.dock.readings.disk);
        }
        if self.shows_speed() {
            // The PC card has counted it already, or not.
            let counted = self.numbers.counted.take();
            let speed = match counted {
                Some(s) => {
                    self.numbers.net = None;
                    s
                }
                None => self.numbers.net.get_or_insert_default().sample(),
            };
            let r = &mut self.dock.readings;
            r.speed = speed;
            push(&mut r.speeds, (speed.0 + speed.1) as f32);
        }
        if graphs && before.is_some() {
            for g in self.dock.gauges() {
                let trail = self.dock.readings.trails.entry(g.meter).or_default();
                push(trail, g.full);
            }
        }
        let moving = graphs || (self.shows_speed() && self.settings.bar.speed_graph);
        if before.is_some_and(|b| moving || b != self.dock.said()) {
            self.request_pc_frame(win);
        }
    }
}

/// Made-up numbers, for a picture.
pub fn demo(dock: &mut Dock) {
    let r = &mut dock.readings;
    (r.cpu_temp, r.gpu_temp) = (Some(61.0), Some(74.0));
    (r.vram, r.disk, r.gpu_fan) = (Some(38.0), Some(4.0), Some(1410.0));
    r.speed = (12.4 * 1048576.0, 86_000.0);
    let wave = |i: usize, k: f32| 0.35 + 0.3 * (i as f32 * k).sin() * (i as f32 * 0.31).cos();
    r.speeds = (0..TRAIL).map(|i| wave(i, 0.7) * 1e7).collect();
    for (k, m) in Meter::ALL.iter().enumerate() {
        let trail = (0..TRAIL).map(|i| wave(i, 0.4 + k as f32 * 0.17));
        dock.readings.trails.insert(*m, trail.collect());
    }
    dock.pc = Some((23.0, 41.0, Some(67.0)));
    dock.pc_temp = Some((74.0, "GPU °C"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_are_short_and_never_longer_than_their_room() {
        assert_eq!(rate(0.0, false, false), "0 KB/s");
        assert_eq!(rate(12.0 * 1024.0, false, false), "12 KB/s");
        assert_eq!(rate(1.25 * 1048576.0, false, false), "1.2 MB/s");
        assert_eq!(rate(1.25e6, true, false), "10.0 Mb/s");
        assert_eq!(rate(118e6, true, false), "944 Mb/s");
        assert_eq!(rate(1.25 * 1048576.0, false, true), "1.2 M");
        for bits in [false, true] {
            for e in 0..110 {
                let t = rate(1.3f64.powi(e), bits, false);
                assert!(t.len() <= "88.8 MB/s".len() || e > 100, "{t}");
            }
        }
    }

    #[test]
    fn the_usual_card_is_as_long_as_ever() {
        let mut d = Dock::new().unwrap();
        assert_eq!(d.pc_len(false), 0.0);
        d.pc = Some((1.0, 2.0, None));
        assert_eq!(d.pc_len(false), 168.0);
        assert_eq!(d.pc_len(true), 3.0 * MINI_H + 8.0);
        d.pc_temp = Some((50.0, "GPU °C"));
        assert_eq!(d.pc_len(false), 222.0);
        assert_eq!(d.gauges().len(), 4);
        d.bar.meters.clear();
        assert_eq!(d.pc_len(false), 0.0);
        assert!(d.speed_len(false) > 80.0);
    }
}
