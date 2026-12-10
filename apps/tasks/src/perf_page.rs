//! The Performance page, as in Task Manager: a list of devices with live thumbnails on the
//! left; the selected device's graph and figures on the right.
//!
//! Counters (PDH) are read at every sample while the window is visible, since the Processes
//! page shows their totals too, on a thread of their own ([`Meter`]: opening the first one
//! takes Windows a sixth of a second); NVML (NVIDIA temperature, power, fan, clocks) only while
//! this page is shown. System facts (processor name, installed memory, GPUs, the network adapter)
//! are read when the page opens.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::{Canvas, Color, Rect};
use crow_theme::{FAINT, MUTED, TEXT};
use crow_win32::Win;
use crow_win32::adapters::{self, Adapter};
use crow_win32::nvidia::{Nvml, Sensors};
use crow_win32::perf::{Counters, Sample};
use crow_win32::sysinfo;

use crate::chrome::{HOVER, LAYER_BORDER, PRESSED_BG, fmt_int};
use crate::list::mem;
use crate::sampler::{HISTORY, Sampler};
use crate::{Hit, Model, utf16};

const LIST_W: f32 = 240.0;
const CARD_H: f32 = 70.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Device {
    #[default]
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

impl Device {
    pub const ALL: [Device; 5] = [
        Device::Cpu,
        Device::Memory,
        Device::Disk,
        Device::Network,
        Device::Gpu,
    ];

    pub fn from_key(k: &str) -> Option<Device> {
        Some(match k {
            "cpu" => Device::Cpu,
            "memory" => Device::Memory,
            "disk" => Device::Disk,
            "network" => Device::Network,
            "gpu" => Device::Gpu,
            _ => return None,
        })
    }

    /// Task Manager's colors per device.
    fn color(self) -> Color {
        match self {
            Device::Cpu => Color::rgba(17, 125, 187, 1.0),
            Device::Memory => Color::rgba(139, 18, 174, 1.0),
            Device::Disk => Color::rgba(77, 166, 12, 1.0),
            Device::Network => Color::rgba(167, 79, 1, 1.0),
            Device::Gpu => Color::rgba(172, 57, 49, 1.0),
        }
    }

    /// A lighter tint for lines on the dark background.
    fn line(self) -> Color {
        match self {
            Device::Cpu => Color::rgba(76, 182, 245, 1.0),
            Device::Memory => Color::rgba(196, 98, 232, 1.0),
            Device::Disk => Color::rgba(130, 214, 70, 1.0),
            Device::Network => Color::rgba(240, 150, 60, 1.0),
            Device::Gpu => Color::rgba(240, 110, 100, 1.0),
        }
    }
}

/// What [`Meter`] read.
pub struct Reading {
    /// `None`: the counters are not available.
    pub sample: Option<Sample>,
    sensors: Option<Sensors>,
    /// The sensors were asked for; the GPU's name, when it has any.
    sensors_read: bool,
    gpu_name: Option<String>,
}

/// The thread that reads the counters. It sleeps until asked.
pub struct Meter {
    ask: Sender<bool>,
    read: Receiver<Reading>,
    asked: bool,
}

impl Meter {
    /// Starts opening the counters. `msg` is posted to `win` with each reading.
    pub fn start(win: Option<Win>, msg: u32) -> Self {
        let (ask, asked) = channel::<bool>();
        let (tell, read) = channel();
        let run = move || {
            let counters = Counters::open_by_process().ok();
            // The first reading after opening is not settled (rate counters need two
            // collections a moment apart): take it and drop it.
            let _ = counters.as_ref().map(Counters::sample);
            let mut nvml: Option<Option<Nvml>> = None;
            while let Ok(sensors) = asked.recv() {
                if sensors {
                    nvml.get_or_insert_with(Nvml::open);
                } else {
                    nvml = None; // not shown: let the driver session go
                }
                let session = nvml.iter().flatten().next();
                let reading = Reading {
                    sample: counters.as_ref().map(Counters::sample),
                    sensors: session.map(Nvml::sample),
                    sensors_read: sensors,
                    gpu_name: session.map(|n| n.name.clone()),
                };
                if tell.send(reading).is_err() {
                    break;
                }
                if let Some(w) = win {
                    w.post(msg, 0, 0);
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name("meter".into()).spawn(run) {
            eprintln!("no performance counters: {e}");
        }
        Self {
            ask,
            read,
            asked: false,
        }
    }

    /// Asks for a reading, with the GPU's sensors or without. False when the last one has not
    /// come yet, or none will.
    pub fn ask(&mut self, sensors: bool) -> bool {
        if self.asked {
            return false;
        }
        self.asked = self.ask.send(sensors).is_ok();
        self.asked
    }

    pub fn take(&mut self) -> Option<Reading> {
        let r = self.read.try_recv().ok();
        self.asked &= r.is_none();
        r
    }

    /// Asks and waits (snapshots).
    pub fn read_now(&mut self, sensors: bool) -> Option<Reading> {
        self.ask(sensors);
        let r = self.read.recv().ok();
        self.asked = false;
        r
    }
}

#[derive(Default)]
pub struct PerfState {
    /// A reading has been seen (the first one is dropped).
    warm: bool,
    pub last: Sample,
    pub cores: Vec<VecDeque<f32>>,
    /// Memory in use, percent.
    pub memory: VecDeque<f32>,
    pub disk_active: VecDeque<f32>,
    pub disk_read: VecDeque<f32>,
    pub disk_write: VecDeque<f32>,
    /// Bits per second.
    pub net_down: VecDeque<f32>,
    pub net_up: VecDeque<f32>,
    pub gpu: VecDeque<f32>,
    /// Dedicated video memory in use, bytes.
    pub vram: VecDeque<f32>,
    pub device: Device,
    /// The CPU graph shows each logical processor.
    pub logical: bool,
    /// The CPU graph shows each logical processor's clock.
    pub clocks: bool,
    pub sensors: Option<Sensors>,
    sensors_read: bool,
    gpu_name: Option<String>,
    cpu_info: Option<sysinfo::Cpu>,
    gpu_info: Vec<sysinfo::Gpu>,
    installed: u64,
    adapter: Option<Adapter>,
}

fn push(q: &mut VecDeque<f32>, v: f32) {
    if q.len() == HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

/// The smallest 1, 2 or 5 times a power of ten that is at least `v` (and at least `min`).
fn nice_max(v: f32, min: f32) -> f32 {
    let v = v.max(min);
    let mut p = 1.0f32;
    while p * 10.0 <= v {
        p *= 10.0;
    }
    for m in [1.0, 2.0, 5.0, 10.0] {
        if p * m >= v {
            return p * m;
        }
    }
    p * 10.0
}

/// Bytes per second: "0 KB/s", "840 KB/s", "12.3 MB/s".
fn byte_rate(b: f64) -> String {
    let kb = b / 1024.0;
    if kb >= 1024.0 {
        format!("{:.1} MB/s", kb / 1024.0)
    } else {
        format!("{kb:.0} KB/s")
    }
}

/// Bits per second: "0 Kbps", "8.0 Kbps", "1.2 Mbps", "1.1 Gbps".
fn bit_rate(b: f64) -> String {
    if b >= 1e9 {
        format!("{:.1} Gbps", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} Mbps", b / 1e6)
    } else if b >= 100.0 {
        format!("{:.1} Kbps", b / 1e3)
    } else {
        "0 Kbps".into()
    }
}

fn ghz(mhz: f64) -> String {
    format!("{:.2} GHz", mhz / 1000.0)
}

/// "1:02:33:12" (days:hours:minutes:seconds), as Task Manager's up time.
fn up_time(ms: u64) -> String {
    let s = ms / 1000;
    format!(
        "{}:{:02}:{:02}:{:02}",
        s / 86_400,
        (s / 3600) % 24,
        (s / 60) % 60,
        s % 60
    )
}

impl PerfState {
    /// Takes a reading in; returns the GPU use of each process (`None` without counters).
    pub fn take(&mut self, r: Reading) -> Option<std::collections::HashMap<u32, f64>> {
        (self.sensors, self.sensors_read) = (r.sensors, r.sensors_read);
        self.gpu_name = r.gpu_name.or(self.gpu_name.take());
        let mut r = r.sample?;
        let gpu = std::mem::take(&mut r.gpu_by_process);
        if !std::mem::replace(&mut self.warm, true) {
            return Some(gpu);
        }
        if self.cores.len() != r.cores.len() {
            self.cores = vec![VecDeque::new(); r.cores.len()];
        }
        for (q, v) in self.cores.iter_mut().zip(&r.cores) {
            push(q, *v as f32);
        }
        push(&mut self.disk_active, r.disk_active.unwrap_or(0.0) as f32);
        push(&mut self.disk_read, r.disk_read as f32);
        push(&mut self.disk_write, r.disk_write as f32);
        push(&mut self.net_down, r.net_down as f32 * 8.0);
        push(&mut self.net_up, r.net_up as f32 * 8.0);
        push(&mut self.gpu, r.gpu.unwrap_or(0.0) as f32);
        push(&mut self.vram, r.vram_used.unwrap_or(0) as f32);
        let has_gpu = r.gpu.is_some();
        self.last = r;
        has_gpu.then_some(gpu)
    }

    /// Adds the memory in use to its graph.
    pub fn sample(&mut self, s: &Sampler) {
        if let Some(m) = s.memory {
            push(
                &mut self.memory,
                m.total.saturating_sub(m.available) as f32 / m.total.max(1) as f32 * 100.0,
            );
        }
    }

    /// Reads what does not change while the page is open.
    pub fn open_static(&mut self) {
        if self.cpu_info.is_none() {
            self.cpu_info = Some(sysinfo::cpu());
            self.gpu_info = sysinfo::gpus();
            self.installed = sysinfo::installed_memory();
        }
        let mut list: Vec<Adapter> = adapters::list()
            .into_iter()
            .filter(|a| {
                a.up && !matches!(a.kind, adapters::Kind::Loopback | adapters::Kind::Tunnel)
            })
            .collect();
        list.sort_by_key(|a| (a.gateways.is_empty(), a.kind != adapters::Kind::Ethernet));
        self.adapter = list.into_iter().next();
    }

    fn base_mhz(&self) -> Option<f64> {
        self.cpu_info.as_ref().and_then(|c| c.mhz).map(|m| m as f64)
    }

    /// The current processor speed: base speed times the performance counter.
    fn speed_mhz(&self) -> Option<f64> {
        Some(self.base_mhz()? * self.last.cpu_perf? / 100.0)
    }

    /// The name of the adapter shown ("Ethernet").
    pub fn adapter_name(&self) -> Option<&str> {
        self.adapter.as_ref().map(|a| a.name.as_str())
    }

    fn vram_total(&self) -> Option<u64> {
        self.sensors
            .and_then(|s| s.memory.map(|(_, t)| t))
            .or_else(|| self.gpu_info.first().map(|g| g.vram).filter(|v| *v > 0))
    }
}

/// What the page shows for one device.
struct Facts {
    title: &'static str,
    name: String,
    /// Large figures, label then value.
    big: Vec<(&'static str, String)>,
    /// The small list on the right.
    small: Vec<(&'static str, String)>,
}

impl Model {
    fn device_rects(&self, body: Rect) -> Vec<(Device, Rect)> {
        Device::ALL
            .iter()
            .enumerate()
            .map(|(i, d)| {
                (
                    *d,
                    Rect::new(body.x, body.y + i as f32 * (CARD_H + 4.0), LIST_W, CARD_H),
                )
            })
            .collect()
    }

    pub fn hit_performance(&self, body: Rect, x: f32, y: f32) -> Option<Hit> {
        self.device_rects(body)
            .into_iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(d, _)| Hit::Device(d))
    }

    fn facts(&self, d: Device) -> Facts {
        let p = &self.perf;
        let s = &self.sampler;
        let na = || "unavailable".to_string();
        match d {
            Device::Cpu => {
                let mut big = vec![
                    ("Utilization", format!("{:.0}%", s.cpu)),
                    ("Speed", p.speed_mhz().map_or_else(na, ghz)),
                ];
                if let Some(t) = p.last.thermal_c {
                    big.push(("Temperature", format!("{t:.0} °C")));
                }
                let perf = s.performance;
                big.push((
                    "Processes",
                    fmt_int(perf.map_or(s.rows.len() as u64, |x| x.processes as u64)),
                ));
                big.push((
                    "Threads",
                    fmt_int(perf.map_or(s.threads, |x| x.threads as u64)),
                ));
                big.push((
                    "Handles",
                    fmt_int(perf.map_or(s.handles, |x| x.handles as u64)),
                ));
                big.push(("Up time", up_time(crow_win32::procs::uptime_ms())));
                let mut small = Vec::new();
                if let Some(m) = p.base_mhz() {
                    small.push(("Base speed", ghz(m)));
                }
                if let Some(c) = &p.cpu_info {
                    if c.cores > 0 {
                        small.push(("Cores", c.cores.to_string()));
                    }
                    small.push(("Logical processors", c.threads.to_string()));
                }
                if let Some(busiest) = p
                    .last
                    .cores
                    .iter()
                    .copied()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                {
                    small.push((
                        "Busiest processor",
                        format!("CPU {} at {:.0}%", busiest.0, busiest.1),
                    ));
                }
                if let Some(perf) = p.last.cpu_perf {
                    small.push(("Performance", format!("{perf:.0}% of base")));
                }
                Facts {
                    title: "CPU",
                    name: p
                        .cpu_info
                        .as_ref()
                        .map_or_else(|| "Processor".into(), |c| c.name.clone()),
                    big,
                    small,
                }
            }
            Device::Memory => {
                let (mut big, mut small) = (Vec::new(), Vec::new());
                match s.memory {
                    Some(m) => {
                        let used = m.total.saturating_sub(m.available);
                        big.push(("In use", mem(used)));
                        big.push(("Available", mem(m.available)));
                        if let Some(x) = s.performance {
                            big.push((
                                "Committed",
                                format!(
                                    "{:.1}/{}",
                                    x.commit_total as f64 / 1_073_741_824.0,
                                    gb(x.commit_limit)
                                ),
                            ));
                            big.push(("Cached", mem(x.cache)));
                            big.push(("Paged pool", mem(x.paged_pool)));
                            big.push(("Non-paged pool", mem(x.nonpaged_pool)));
                        }
                        if p.installed > 0 {
                            small.push(("Installed", gb(p.installed)));
                            small.push((
                                "Hardware reserved",
                                mem(p.installed.saturating_sub(m.total)),
                            ));
                        }
                        small.push(("Usable", gb(m.total)));
                        small.push((
                            "In use",
                            format!("{:.0}%", used as f64 / m.total.max(1) as f64 * 100.0),
                        ));
                    }
                    None => big.push(("In use", na())),
                }
                Facts {
                    title: "Memory",
                    name: s.memory.map_or_else(String::new, |m| gb(m.total)),
                    big,
                    small,
                }
            }
            Device::Disk => {
                let big = vec![
                    (
                        "Active time",
                        p.last.disk_active.map_or_else(na, |a| format!("{a:.0}%")),
                    ),
                    ("Read speed", byte_rate(p.last.disk_read)),
                    ("Write speed", byte_rate(p.last.disk_write)),
                ];
                let peak = |q: &VecDeque<f32>| q.iter().copied().fold(0.0f32, f32::max) as f64;
                let small = vec![
                    ("Peak read (60 s)", byte_rate(peak(&p.disk_read))),
                    ("Peak write (60 s)", byte_rate(peak(&p.disk_write))),
                    ("Covers", "every physical disk".to_string()),
                ];
                Facts {
                    title: "Disk",
                    name: "All physical disks".into(),
                    big,
                    small,
                }
            }
            Device::Network => {
                let big = vec![
                    ("Send", bit_rate(p.last.net_up * 8.0)),
                    ("Receive", bit_rate(p.last.net_down * 8.0)),
                ];
                let mut small = Vec::new();
                if let Some(a) = &p.adapter {
                    small.push(("Adapter name", a.name.clone()));
                    small.push(("Connection type", a.kind.label().to_string()));
                    if let Some(sp) = a.speed {
                        small.push(("Link speed", adapters::speed_text(sp)));
                    }
                    if let Some(ip) = a.ipv4.first() {
                        small.push(("IPv4 address", ip.to_string()));
                    }
                    if let Some(ip) = a.ipv6.first() {
                        small.push(("IPv6 address", ip.to_string()));
                    }
                } else {
                    small.push(("Adapter", "no connected adapter".into()));
                }
                Facts {
                    title: p.adapter.as_ref().map_or("Network", |a| a.kind.label()),
                    name: p
                        .adapter
                        .as_ref()
                        .map_or_else(String::new, |a| a.description.clone()),
                    big,
                    small,
                }
            }
            Device::Gpu => {
                let sn = p.sensors.unwrap_or_default();
                let mut big = vec![(
                    "Utilization",
                    p.last
                        .gpu
                        .map_or_else(na, |g| format!("{:.0}%", g.max(0.0))),
                )];
                let used = sn.memory.map(|(u, _)| u).or(p.last.vram_used);
                if let Some(u) = used {
                    big.push((
                        "Dedicated memory",
                        match p.vram_total() {
                            Some(t) => format!("{:.1} / {}", u as f64 / 1_073_741_824.0, gb(t)),
                            None => gb(u),
                        },
                    ));
                }
                if let Some(t) = sn.temp_c {
                    big.push(("Temperature", format!("{t} °C")));
                }
                if let Some(w) = sn.power_w {
                    big.push((
                        "Power",
                        match sn.power_limit_w {
                            Some(l) => format!("{w:.0} / {l:.0} W"),
                            None => format!("{w:.0} W"),
                        },
                    ));
                }
                if let Some(f) = sn.fan_pct {
                    big.push(("Fan", format!("{f}%")));
                }
                if let Some(c) = sn.core_mhz {
                    big.push(("Core clock", format!("{} MHz", fmt_int(c.into()))));
                }
                if let Some(c) = sn.mem_mhz {
                    big.push(("Memory clock", format!("{} MHz", fmt_int(c.into()))));
                }
                let mut small = Vec::new();
                if let Some(g) = p.gpu_info.first() {
                    if g.vram > 0 && used.is_none() {
                        small.push(("Dedicated memory", gb(g.vram)));
                    }
                    if g.shared > 0 {
                        small.push(("Shared memory", gb(g.shared)));
                    }
                }
                if let Some(l) = sn.load_pct {
                    small.push(("Load (driver)", format!("{l}%")));
                }
                if p.sensors.is_none() && p.sensors_read {
                    small.push(("Sensors", "NVIDIA driver not found".into()));
                }
                Facts {
                    title: "GPU 0",
                    name: p
                        .gpu_name
                        .clone()
                        .or_else(|| p.gpu_info.first().map(|g| g.name.clone()))
                        .unwrap_or_default(),
                    big,
                    small,
                }
            }
        }
    }

    /// The selected device's figures as text, for Copy.
    pub fn perf_summary(&self) -> String {
        let f = self.facts(self.perf.device);
        let mut out = format!("{}\n{}\n\n", f.title, f.name);
        for (k, v) in f.big.iter().chain(&f.small) {
            out.push_str(&format!("{k}: {v}\n"));
        }
        out.push_str(&self.details_text(self.perf.device));
        out
    }

    /// The two lines under a device's name in the list.
    fn card_lines(&self, d: Device) -> (String, String) {
        let p = &self.perf;
        let s = &self.sampler;
        match d {
            Device::Cpu => (
                match p.speed_mhz() {
                    Some(m) => format!("{:.0}%  {}", s.cpu, ghz(m)),
                    None => format!("{:.0}%", s.cpu),
                },
                p.cpu_info
                    .as_ref()
                    .map_or_else(String::new, |c| format!("{} cores", c.cores)),
            ),
            Device::Memory => match s.memory {
                Some(m) => {
                    let used = m.total.saturating_sub(m.available);
                    (
                        format!(
                            "{:.1}/{:.1} GB ({:.0}%)",
                            used as f64 / 1_073_741_824.0,
                            m.total as f64 / 1_073_741_824.0,
                            used as f64 / m.total.max(1) as f64 * 100.0
                        ),
                        String::new(),
                    )
                }
                None => ("unavailable".into(), String::new()),
            },
            Device::Disk => (
                p.last
                    .disk_active
                    .map_or_else(|| "All disks".into(), |a| format!("{a:.0}% active")),
                format!(
                    "R {}  W {}",
                    byte_rate(p.last.disk_read),
                    byte_rate(p.last.disk_write)
                ),
            ),
            Device::Network => (
                p.adapter.as_ref().map_or_else(String::new, |a| {
                    if a.name == a.kind.label() {
                        a.description.clone()
                    } else {
                        a.name.clone()
                    }
                }),
                format!(
                    "S: {}  R: {}",
                    bit_rate(p.last.net_up * 8.0),
                    bit_rate(p.last.net_down * 8.0)
                ),
            ),
            Device::Gpu => (
                p.gpu_name
                    .clone()
                    .or_else(|| p.gpu_info.first().map(|g| g.name.clone()))
                    .unwrap_or_default(),
                match (p.last.gpu, p.sensors.and_then(|s| s.temp_c)) {
                    (Some(g), Some(t)) => format!("{:.0}%  ({t} °C)", g.max(0.0)),
                    (Some(g), None) => format!("{:.0}%", g.max(0.0)),
                    _ => "unavailable".into(),
                },
            ),
        }
    }

    /// The series a device's thumbnail shows, with its scale.
    fn thumb_series(&self, d: Device) -> (Vec<&VecDeque<f32>>, f32) {
        let p = &self.perf;
        match d {
            Device::Cpu => (vec![&self.sampler.history], 100.0),
            Device::Memory => (vec![&p.memory], 100.0),
            Device::Disk => (vec![&p.disk_active], 100.0),
            Device::Network => {
                let m = p
                    .net_down
                    .iter()
                    .chain(&p.net_up)
                    .copied()
                    .fold(0.0, f32::max);
                (vec![&p.net_down, &p.net_up], nice_max(m, 100_000.0))
            }
            Device::Gpu => (vec![&p.gpu], 100.0),
        }
    }

    pub fn draw_performance(&self, c: &mut Canvas<'_>, body: Rect) {
        let st = &self.st;
        // Device list.
        for (d, r) in self.device_rects(body) {
            let on = self.perf.device == d;
            if on {
                c.fill_round_rect(r, 6.0, PRESSED_BG);
            } else if self.hover == Some(Hit::Device(d)) {
                c.fill_round_rect(r, 6.0, HOVER);
            }
            let g = Rect::new(r.x + 8.0, r.y + 10.0, 74.0, r.h - 20.0);
            let (series, max) = self.thumb_series(d);
            let colored: Vec<(&VecDeque<f32>, Color)> = series
                .iter()
                .enumerate()
                .map(|(i, q)| {
                    (
                        *q,
                        if i == 0 {
                            d.line()
                        } else {
                            d.line().with_alpha(0.6)
                        },
                    )
                })
                .collect();
            graph(c, g, &colored, max, d, false);
            let tx = g.right() + 12.0;
            let tw = r.right() - tx - 8.0;
            let title = match d {
                Device::Network => self
                    .perf
                    .adapter
                    .as_ref()
                    .map_or("Network", |a| a.kind.label()),
                Device::Gpu => "GPU 0",
                Device::Cpu => "CPU",
                Device::Memory => "Memory",
                Device::Disk => "Disk",
            };
            c.text(
                &utf16(title),
                &st.device_title,
                Rect::new(tx, r.y + 8.0, tw, 20.0),
                TEXT,
            );
            let (a, b) = self.card_lines(d);
            c.text(
                &utf16(&a),
                &st.small,
                Rect::new(tx, r.y + 28.0, tw, 18.0),
                MUTED,
            );
            c.text(
                &utf16(&b),
                &st.small,
                Rect::new(tx, r.y + 45.0, tw, 18.0),
                MUTED,
            );
        }
        c.fill_rect(
            Rect::new(body.x + LIST_W + 12.0, body.y, 1.0, body.h - 8.0),
            LAYER_BORDER,
        );

        // The selected device.
        let d = self.perf.device;
        let f = self.facts(d);
        let x = body.x + LIST_W + 32.0;
        let w = (body.right() - x).max(0.0);
        c.text(
            &utf16(f.title),
            &st.big_title,
            Rect::new(x, body.y - 4.0, w * 0.4, 40.0),
            TEXT,
        );
        c.text(
            &utf16(&f.name),
            &st.device_name,
            Rect::new(x + w * 0.3, body.y + 4.0, w * 0.7, 30.0),
            TEXT,
        );
        // Three figures beside each other, where there is room for them.
        let half = w * 0.56;
        let cols = if half / 3.0 < 100.0 { 2 } else { 3 };
        let rows = f.big.len().div_ceil(cols).max(1) as f32;
        let figures_h = (rows * 52.0).max(f.small.len() as f32 * 22.0) + 8.0;
        let gtop = body.y + 64.0;
        let details_h = self.details_height(d, body.bottom() - gtop - figures_h - 44.0);
        let stats_h = figures_h + details_h;
        let gh = (body.bottom() - gtop - stats_h - 44.0).max(80.0);
        let p = &self.perf;
        let label = |c: &mut Canvas<'_>, r: Rect, left: &str, right: &str| {
            c.text(
                &utf16(left),
                &st.small,
                Rect::new(r.x, r.y - 20.0, r.w * 0.7, 18.0),
                MUTED,
            );
            c.text(
                &utf16(right),
                &st.small_r,
                Rect::new(r.x + r.w * 0.3, r.y - 20.0, r.w * 0.7, 18.0),
                MUTED,
            );
        };
        let axis = |c: &mut Canvas<'_>, r: Rect, right: &str| {
            c.text(
                &utf16("60 seconds"),
                &st.small,
                Rect::new(r.x, r.bottom() + 2.0, r.w * 0.5, 18.0),
                FAINT,
            );
            c.text(
                &utf16(right),
                &st.small_r,
                Rect::new(r.x + r.w * 0.5, r.bottom() + 2.0, r.w * 0.5, 18.0),
                FAINT,
            );
        };
        let full = Rect::new(x, gtop, w, gh);
        // Two graphs stacked: the main one takes two thirds.
        let split = |r: Rect| {
            let top = Rect::new(r.x, r.y, r.w, (r.h - 40.0) * 0.64);
            let bottom = Rect::new(r.x, top.bottom() + 40.0, r.w, r.h - top.h - 40.0);
            (top, bottom)
        };
        match d {
            Device::Cpu if self.perf.clocks => self.draw_clocks(c, full),
            Device::Cpu if self.perf.logical && !p.cores.is_empty() => {
                label(
                    c,
                    full,
                    "% Utilization over 60 seconds, each logical processor",
                    "100%",
                );
                let n = p.cores.len();
                let cols = (n as f32 * full.w / full.h.max(1.0)).sqrt().ceil().max(1.0) as usize;
                let cols = cols.min(n);
                let rows = n.div_ceil(cols);
                let gap = 4.0;
                let cw = (full.w - (cols - 1) as f32 * gap) / cols as f32;
                let ch = (full.h - (rows - 1) as f32 * gap) / rows as f32;
                for (i, q) in p.cores.iter().enumerate() {
                    let r = Rect::new(
                        full.x + (i % cols) as f32 * (cw + gap),
                        full.y + (i / cols) as f32 * (ch + gap),
                        cw,
                        ch,
                    );
                    graph(c, r, &[(q, d.line())], 100.0, d, false);
                }
                axis(c, full, "0");
            }
            Device::Cpu => {
                label(c, full, "% Utilization over 60 seconds", "100%");
                graph(
                    c,
                    full,
                    &[(&self.sampler.history, d.line())],
                    100.0,
                    d,
                    true,
                );
                axis(c, full, "0");
            }
            Device::Memory => {
                let bar_h = 30.0;
                let g = Rect::new(full.x, full.y, full.w, full.h - bar_h - 40.0);
                label(
                    c,
                    g,
                    "Memory usage",
                    &self
                        .sampler
                        .memory
                        .map_or_else(String::new, |m| gb(m.total)),
                );
                graph(c, g, &[(&p.memory, d.line())], 100.0, d, true);
                axis(c, g, "0");
                let bar = Rect::new(full.x, g.bottom() + 40.0, full.w, bar_h);
                label(c, bar, "Memory composition", "");
                c.stroke_round_rect(bar.inset(0.5, 0.5), 2.0, d.line().with_alpha(0.7), 1.0);
                if let Some(m) = self.sampler.memory {
                    let total = m.total.max(1) as f32;
                    let used = m.total.saturating_sub(m.available) as f32;
                    let cached = self
                        .sampler
                        .performance
                        .map_or(0.0, |x| (x.cache as f32).min(m.available as f32));
                    let u = Rect::new(
                        bar.x + 1.0,
                        bar.y + 1.0,
                        (bar.w - 2.0) * used / total,
                        bar.h - 2.0,
                    );
                    c.fill_rect(u, d.color().with_alpha(0.65));
                    c.fill_rect(
                        Rect::new(u.right(), u.y, (bar.w - 2.0) * cached / total, u.h),
                        d.color().with_alpha(0.25),
                    );
                    c.fill_rect(Rect::new(u.right(), u.y, 1.0, u.h), d.line());
                }
            }
            Device::Disk => {
                let (top, bottom) = split(full);
                label(c, top, "Active time", "100%");
                graph(c, top, &[(&p.disk_active, d.line())], 100.0, d, true);
                axis(c, top, "0");
                let m = p
                    .disk_read
                    .iter()
                    .chain(&p.disk_write)
                    .copied()
                    .fold(0.0, f32::max);
                let max = nice_max(m, 102_400.0);
                label(
                    c,
                    bottom,
                    "Disk transfer rate (read, write)",
                    &byte_rate(max as f64),
                );
                graph(
                    c,
                    bottom,
                    &[
                        (&p.disk_read, d.line()),
                        (&p.disk_write, d.line().with_alpha(0.55)),
                    ],
                    max,
                    d,
                    true,
                );
                axis(c, bottom, "0");
            }
            Device::Network => {
                let m = p
                    .net_down
                    .iter()
                    .chain(&p.net_up)
                    .copied()
                    .fold(0.0, f32::max);
                let max = nice_max(m, 100_000.0);
                label(c, full, "Throughput (receive, send)", &bit_rate(max as f64));
                graph(
                    c,
                    full,
                    &[
                        (&p.net_down, d.line()),
                        (&p.net_up, d.line().with_alpha(0.55)),
                    ],
                    max,
                    d,
                    true,
                );
                axis(c, full, "0");
            }
            Device::Gpu => {
                let (top, bottom) = split(full);
                label(c, top, "3D", "100%");
                graph(c, top, &[(&p.gpu, d.line())], 100.0, d, true);
                axis(c, top, "0");
                let total = p.vram_total().unwrap_or(0) as f32;
                let max = if total > 0.0 {
                    total
                } else {
                    nice_max(p.vram.iter().copied().fold(0.0, f32::max), 1_073_741_824.0)
                };
                label(c, bottom, "Dedicated GPU memory usage", &gb(max as u64));
                graph(c, bottom, &[(&p.vram, d.line())], max, d, true);
            }
        }

        // Figures: large ones in rows of three on the left, the small list on the right.
        let sy = full.bottom() + 30.0;
        let colw = half / cols as f32;
        for (i, (k, v)) in f.big.iter().enumerate() {
            let r = Rect::new(
                x + (i % cols) as f32 * colw,
                sy + (i / cols) as f32 * 52.0,
                colw - 8.0,
                52.0,
            );
            c.text(&utf16(k), &st.small, Rect::new(r.x, r.y, r.w, 18.0), MUTED);
            let v = utf16(v);
            // Smaller rather than cut off.
            let style = match self.renderer.measure(&v, &st.stat_value) > r.w {
                true => &st.stat_small,
                false => &st.stat_value,
            };
            c.text(&v, style, Rect::new(r.x, r.y + 18.0, r.w, 28.0), TEXT);
        }
        if details_h > 0.0 {
            self.draw_details(c, d, Rect::new(x, sy + figures_h, w, details_h));
        }
        let sx = x + half + 16.0;
        for (i, (k, v)) in f.small.iter().enumerate() {
            let y = sy + i as f32 * 22.0;
            let room = x + w - sx;
            let first = (room - 70.0).clamp(80.0, 150.0);
            c.text(
                &utf16(k),
                &st.small,
                Rect::new(sx, y, first - 4.0, 22.0),
                MUTED,
            );
            c.text(
                &utf16(v),
                &st.small,
                Rect::new(sx + first, y, (room - first).max(0.0), 22.0),
                TEXT,
            );
        }
    }
}

/// "31.6 GB".
fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1_073_741_824.0)
}

/// A Task Manager graph: a bordered box with a grid, each series as a filled area and line,
/// newest on the right. `grid` draws the ten-by-ten grid (large graphs).
pub fn graph(
    c: &mut Canvas<'_>,
    r: Rect,
    series: &[(&VecDeque<f32>, Color)],
    max: f32,
    d: Device,
    grid: bool,
) {
    c.fill_rect(r, Color::rgba(0, 0, 0, 0.18));
    if grid {
        let lc = d.color().with_alpha(0.22);
        for k in 1..10 {
            let gx = r.x + r.w * k as f32 / 10.0;
            c.fill_rect(Rect::new(gx, r.y, 1.0, r.h), lc);
            let gy = r.y + r.h * k as f32 / 10.0;
            c.fill_rect(Rect::new(r.x, gy, r.w, 1.0), lc);
        }
    }
    let step = r.w / (HISTORY - 1) as f32;
    let max = max.max(1e-3);
    for (q, color) in series {
        let n = q.len();
        if n < 2 {
            continue;
        }
        let x0 = r.right() - (n - 1) as f32 * step;
        let y_of = |v: f32| r.bottom() - r.h * (v / max).clamp(0.0, 1.0);
        let line: Vec<(f32, f32)> = q
            .iter()
            .enumerate()
            .map(|(k, v)| (x0 + k as f32 * step, y_of(*v)))
            .collect();
        let mut area = line.clone();
        area.push((r.right(), r.bottom()));
        area.push((x0, r.bottom()));
        // The corners of a line that goes up and down stick out.
        c.clip(r, |c| {
            c.fill_polygon(&area, color.with_alpha(0.18));
            c.polyline(&line, *color, 1.4);
        });
    }
    c.stroke_round_rect(r.inset(0.5, 0.5), 0.0, d.line().with_alpha(0.7), 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_and_rates() {
        assert_eq!(nice_max(0.0, 100.0), 100.0);
        assert_eq!(nice_max(130.0, 100.0), 200.0);
        assert_eq!(nice_max(3_100.0, 100.0), 5_000.0);
        assert_eq!(nice_max(9_999.0, 100.0), 10_000.0);
        assert_eq!(bit_rate(10.0), "0 Kbps");
        assert_eq!(bit_rate(8_000.0), "8.0 Kbps");
        assert_eq!(bit_rate(1_200_000.0), "1.2 Mbps");
        assert_eq!(byte_rate(2048.0), "2 KB/s");
        assert_eq!(up_time(((26 * 60 + 1) * 60 + 5) * 1000), "1:02:01:05");
    }
}
