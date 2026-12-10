//! What is read at every tick: performance counters, the graphics cards, network counters and
//! the sensors other programs share. A few milliseconds in all, on the sensors worker.

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use crow_win32::hw::gpu::{self, Nvml};
use crow_win32::hw::pdh::{Counter, Query};
use crow_win32::hw::{cpu, drive, net, shared};

use super::{Group, Reading, Unit, Value, maybe, missing, num, scope, temp, text};

/// What to do about sensors no ordinary program can read.
pub const NEEDS_DRIVER: &str = "needs a kernel driver, which CrowShell doesn't ship. It shows here while HWiNFO (Shared Memory Support on) or LibreHardwareMonitor runs";

pub struct Fast {
    q: Option<Query>,
    cpu: Option<Cpu>,
    memory: Option<Memory>,
    disk: Option<Disk>,
    gpu: Option<Gpu>,
    net: Option<Net>,
    others: bool,
}

/// Rates need two readings this far apart: wait that long after `open`.
pub const SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

struct Cpu {
    name: String,
    topology: cpu::Topology,
    clock: Option<Counter>,
    load: Option<Counter>,
    perf: Option<Counter>,
    parked: Option<Counter>,
    limit: Option<Counter>,
    c1: Option<Counter>,
    c2: Option<Counter>,
    c3: Option<Counter>,
    dpc_time: Option<Counter>,
    isr_time: Option<Counter>,
    dpcs: Option<Counter>,
    interrupts: Option<Counter>,
    switches: Option<Counter>,
    syscalls: Option<Counter>,
    queue: Option<Counter>,
    power: Option<Counter>,
    zones: Option<Counter>,
}

struct Memory {
    faults: Option<Counter>,
    demand: Option<Counter>,
    hard: Option<Counter>,
    out: Option<Counter>,
    standby: [Option<Counter>; 3],
    modified: Option<Counter>,
    free: Option<Counter>,
    /// The process that holds the compressed pages.
    store: Option<u32>,
}

struct Disk {
    drives: Vec<drive::Drive>,
    idle: Option<Counter>,
    read: Option<Counter>,
    write: Option<Counter>,
    read_lat: Option<Counter>,
    write_lat: Option<Counter>,
    queue: Option<Counter>,
    reads: Option<Counter>,
    writes: Option<Counter>,
}

struct Gpu {
    nvml: Option<Nvml>,
    adapters: Vec<gpu::Adapter>,
    by_process: Option<Counter>,
    engines: Option<Counter>,
    /// Readings so far, and what each card last sent and received over PCIe: the driver takes
    /// 60 ms to measure it, so not at every reading.
    n: u32,
    pcie: HashMap<usize, (Option<u32>, Option<u32>)>,
    names: HashMap<u32, String>,
}

struct Net {
    last: HashMap<String, net::Interface>,
    at: Instant,
}

impl Fast {
    pub fn open(what: u32) -> Self {
        let q = Query::open();
        let on = |bit: u32| what & bit != 0;
        let add = |path: &str| q.as_ref().and_then(|q| q.add(path));
        let info = |name: &str| add(&format!(r"\Processor Information(*)\{name}"));
        let total = |name: &str| add(&format!(r"\Processor Information(_Total)\{name}"));
        let cpu = on(scope::CPU).then(|| Cpu {
            name: crow_win32::sysinfo::cpu().name,
            topology: cpu::topology(),
            clock: info("Actual Frequency"),
            load: info("% Processor Time"),
            perf: total("% Processor Performance"),
            parked: info("Parking Status"),
            limit: total("% Performance Limit"),
            c1: total("% C1 Time"),
            c2: total("% C2 Time"),
            c3: total("% C3 Time"),
            dpc_time: info("% DPC Time"),
            isr_time: info("% Interrupt Time"),
            dpcs: total("DPCs Queued/sec"),
            interrupts: total("Interrupts/sec"),
            switches: add(r"\System\Context Switches/sec"),
            syscalls: add(r"\System\System Calls/sec"),
            queue: add(r"\System\Processor Queue Length"),
            power: add(r"\Energy Meter(*)\Power"),
            zones: add(r"\Thermal Zone Information(*)\High Precision Temperature"),
        });
        let mem = |name: &str| add(&format!(r"\Memory\{name}"));
        let memory = on(scope::MEMORY).then(|| Memory {
            faults: mem("Page Faults/sec"),
            demand: mem("Demand Zero Faults/sec"),
            hard: mem("Page Reads/sec"),
            out: mem("Pages Output/sec"),
            standby: [
                mem("Standby Cache Reserve Bytes"),
                mem("Standby Cache Normal Priority Bytes"),
                mem("Standby Cache Core Bytes"),
            ],
            modified: mem("Modified Page List Bytes"),
            free: mem("Free & Zero Page List Bytes"),
            store: crow_win32::procs::snapshot()
                .unwrap_or_default()
                .iter()
                .find(|p| p.exe == "Memory Compression")
                .map(|p| p.pid),
        });
        let dsk = |name: &str| add(&format!(r"\PhysicalDisk(*)\{name}"));
        let disk = on(scope::DISK).then(|| Disk {
            drives: drive::list(),
            idle: dsk("% Idle Time"),
            read: dsk("Disk Read Bytes/sec"),
            write: dsk("Disk Write Bytes/sec"),
            read_lat: dsk("Avg. Disk sec/Read"),
            write_lat: dsk("Avg. Disk sec/Write"),
            queue: dsk("Current Disk Queue Length"),
            reads: dsk("Disk Reads/sec"),
            writes: dsk("Disk Writes/sec"),
        });
        let gpu = on(scope::GPU).then(|| {
            let adapters = gpu::adapters();
            let nvml = Nvml::open();
            // Engine counters name every process: only for cards NVML does not cover.
            let others = adapters.iter().any(|a| a.vendor != NVIDIA);
            Gpu {
                by_process: add(r"\GPU Process Memory(*)\Dedicated Usage"),
                engines: others
                    .then(|| add(r"\GPU Engine(*engtype_3D)\Utilization Percentage"))
                    .flatten(),
                nvml,
                adapters,
                n: 0,
                pcie: HashMap::new(),
                names: HashMap::new(),
            }
        });
        if let Some(q) = &q {
            q.collect(); // rates need a first reading
        }
        Self {
            cpu,
            memory,
            disk,
            gpu,
            net: on(scope::NET).then(|| Net {
                last: net::interfaces()
                    .into_iter()
                    .map(|i| (i.alias.clone(), i))
                    .collect(),
                at: Instant::now(),
            }),
            others: on(scope::OTHERS),
            q,
        }
    }

    pub fn read(&mut self) -> Vec<Group> {
        let mut out = Vec::new();
        if let Some(q) = &self.q {
            q.collect();
            if let Some(c) = &self.cpu {
                c.read(q, &mut out);
            }
            if let Some(m) = &self.memory {
                m.read(q, &mut out);
            }
            if let Some(d) = &self.disk {
                d.read(q, &mut out);
            }
            if let Some(g) = &mut self.gpu {
                g.read(q, &mut out);
            }
        }
        if let Some(n) = &mut self.net {
            n.read(&mut out);
        }
        if self.others {
            shared_groups(&mut out);
        }
        out
    }
}

/// Figures of every logical processor, in processor order ("0,3" is group 0, processor 3).
fn per_processor(q: &Query, c: Option<Counter>) -> Vec<f64> {
    let Some(c) = c else {
        return Vec::new();
    };
    let mut v: Vec<((u32, u32), f64)> = q
        .array(c)
        .into_iter()
        .filter_map(|(n, v)| {
            let (g, p) = n.split_once(',')?;
            Some(((g.parse().ok()?, p.parse().ok()?), v))
        })
        .collect();
    v.sort_by_key(|(k, _)| *k);
    v.into_iter().map(|(_, v)| v).collect()
}

/// "RAPL_Package0_Core3_CORE" and its kin as words; `None` for a total.
pub(super) fn meter_name(n: &str) -> Option<String> {
    if n == "_Total" {
        return None;
    }
    let rest = n.strip_prefix("RAPL_").unwrap_or(n);
    let mut parts = rest.split('_');
    let package = parts.next()?.strip_prefix("Package")?;
    let tail: Vec<&str> = parts.collect();
    let name = match tail.as_slice() {
        ["PKG"] => "Package power".to_string(),
        ["PP0"] => "Cores power".to_string(),
        ["PP1"] => "Integrated graphics power".to_string(),
        ["DRAM"] => "Memory power".to_string(),
        [core, "CORE"] => format!("Core {} power", core.strip_prefix("Core")?),
        other => other.join(" "),
    };
    Some(if package == "0" {
        name
    } else {
        format!("{name} (package {package})")
    })
}

impl Cpu {
    fn read(&self, q: &Query, out: &mut Vec<Group>) {
        let get = |c: Option<Counter>| c.and_then(|c| q.value(c));
        let mut g = Group::new("cpu", self.name.clone(), '\u{E950}', 0);
        // These two go when another program shares them (`State::absorb`).
        g.push(missing("Temperature", NEEDS_DRIVER));
        g.push(missing("Core voltage", NEEDS_DRIVER));
        let clocks = per_processor(q, self.clock);
        let loads = per_processor(q, self.load);
        let busy = |v: &[f64]| {
            v.iter()
                .copied()
                .fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))))
        };
        if !loads.is_empty() {
            g.push(num(
                "Utilization",
                (loads.iter().sum::<f64>() / loads.len() as f64).clamp(0.0, 100.0),
                Unit::Percent,
            ));
        }
        g.readings
            .extend(maybe("Busiest processor", busy(&loads), Unit::Percent));
        if !clocks.is_empty() {
            g.push(num(
                "Average effective clock",
                clocks.iter().sum::<f64>() / clocks.len() as f64,
                Unit::Mhz,
            ));
        }
        g.readings
            .extend(maybe("Highest effective clock", busy(&clocks), Unit::Mhz));
        g.readings
            .extend(maybe("Speed against base", get(self.perf), Unit::Percent));

        // Power, from the processor's own meters.
        let mut cores = Group::new("cpu-power", "Processor: power per core", '\u{E945}', 2);
        let mut powers: Vec<(String, f64)> = self
            .power
            .map(|c| q.array(c))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(n, mw)| Some((meter_name(&n)?, mw / 1000.0)))
            .collect();
        powers.sort_by(|a, b| crow_win32::files::natural(&a.0, &b.0));
        let mut sum = 0.0;
        for (n, w) in powers {
            if n.starts_with("Core ") {
                sum += w;
                cores.push(num(n, w, Unit::Watt));
            } else {
                g.push(num(n, w, Unit::Watt));
            }
        }
        if !cores.readings.is_empty() {
            g.push(num("All cores power", sum, Unit::Watt));
        } else if !g.readings.iter().any(|r| r.name.contains("power")) {
            g.push(missing(
                "Package power",
                "this PC publishes no energy meter to Windows",
            ));
        }
        let mut zones: Vec<f64> = self
            .zones
            .map(|c| q.array(c))
            .unwrap_or_default()
            .iter()
            .map(|(_, v)| v / 10.0 - 273.15)
            .filter(|c| (-20.0..150.0).contains(c))
            .collect();
        zones.sort_by(f64::total_cmp);
        for (i, c) in zones.iter().enumerate() {
            g.push(temp(format!("Thermal zone {}", i + 1), *c, 70.0, 90.0));
        }
        if let Some(l) = get(self.limit) {
            g.push(num("Performance limit", l, Unit::Percent));
        }
        let parked = per_processor(q, self.parked);
        if !parked.is_empty() {
            g.push(num(
                "Parked processors",
                parked.iter().filter(|p| **p > 0.0).count() as f64,
                Unit::Count,
            ));
        }
        for (n, c) in [
            ("Time in C1 (light sleep)", self.c1),
            ("Time in C2 (sleep)", self.c2),
            ("Time in C3 (deep sleep)", self.c3),
        ] {
            if let Some(v) = get(c) {
                g.push(num(n, v.clamp(0.0, 100.0), Unit::Percent));
            }
        }
        for (n, c) in [
            ("Interrupt time, busiest processor", self.isr_time),
            ("DPC time, busiest processor", self.dpc_time),
        ] {
            g.readings
                .extend(maybe(n, busy(&per_processor(q, c)), Unit::Percent));
        }
        for (n, c) in [
            ("Interrupts", self.interrupts),
            ("Deferred procedure calls (DPCs)", self.dpcs),
            ("Context switches", self.switches),
            ("System calls", self.syscalls),
        ] {
            g.readings.extend(maybe(n, get(c), Unit::PerSec));
        }
        g.readings.extend(maybe(
            "Threads waiting to run",
            get(self.queue),
            Unit::Count,
        ));
        out.push(g);

        let label = |i: usize| match self.topology.logical.get(i) {
            Some(l) => format!("CPU {i} (core {})", l.core),
            None => format!("CPU {i}"),
        };
        for (key, title, rank, values, unit) in [
            (
                "cpu-clock",
                "Processor: effective clocks",
                1,
                &clocks,
                Unit::Mhz,
            ),
            ("cpu-load", "Processor: load", 3, &loads, Unit::Percent),
        ] {
            if !values.is_empty() {
                let mut g = Group::new(key, title, '\u{E950}', rank);
                g.readings = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| num(label(i), v.max(0.0), unit))
                    .collect();
                out.push(g);
            }
        }
        if !cores.readings.is_empty() {
            out.push(cores);
        }
    }
}

impl Memory {
    fn read(&self, q: &Query, out: &mut Vec<Group>) {
        let get = |c: Option<Counter>| c.and_then(|c| q.value(c));
        let mut g = Group::new("memory", "Memory", '\u{E964}', 10);
        if let Some(m) = crow_win32::procs::memory() {
            let used = m.total.saturating_sub(m.available);
            g.push(num(
                "Load",
                used as f64 / m.total.max(1) as f64 * 100.0,
                Unit::Percent,
            ));
            g.push(num("In use", used as f64, Unit::Bytes));
            g.push(num("Available", m.available as f64, Unit::Bytes));
        }
        if let Some(p) = crow_win32::procs::performance() {
            g.push(num("Committed", p.commit_total as f64, Unit::Bytes));
            g.push(num("Commit limit", p.commit_limit as f64, Unit::Bytes));
            g.push(num("Cached", p.cache as f64, Unit::Bytes));
            if let Some(s) = self.store.and_then(crow_win32::procs::stats) {
                g.push(num(
                    "Compressed, held in",
                    s.working_set as f64,
                    Unit::Bytes,
                ));
            }
            let standby: Vec<f64> = self.standby.iter().filter_map(|c| get(*c)).collect();
            if !standby.is_empty() {
                g.push(num("Standby", standby.iter().sum(), Unit::Bytes));
            }
            g.readings
                .extend(maybe("Modified", get(self.modified), Unit::Bytes));
            g.readings
                .extend(maybe("Free and zeroed", get(self.free), Unit::Bytes));
            g.push(num("Paged pool", p.paged_pool as f64, Unit::Bytes));
            g.push(num("Non-paged pool", p.nonpaged_pool as f64, Unit::Bytes));
        }
        for (n, c) in [
            ("Page faults", self.faults),
            ("Demand-zero faults", self.demand),
            ("Hard faults (read from disk)", self.hard),
            ("Pages written to disk", self.out),
        ] {
            g.readings.extend(maybe(n, get(c), Unit::PerSec));
        }
        out.push(g);
    }
}

/// "2 C:" is disk 2 holding C:.
pub(super) fn disk_instance(n: &str) -> Option<(u32, String)> {
    let (number, letters) = n.split_once(' ').unwrap_or((n, ""));
    Some((number.parse().ok()?, letters.to_string()))
}

impl Disk {
    fn read(&self, q: &Query, out: &mut Vec<Group>) {
        let table = |c: Option<Counter>| -> HashMap<u32, f64> {
            c.map(|c| q.array(c))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(n, v)| Some((disk_instance(&n)?.0, v)))
                .collect()
        };
        let letters: HashMap<u32, String> = self
            .idle
            .map(|c| q.array(c))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(n, _)| disk_instance(&n))
            .collect();
        let (idle, read, write) = (table(self.idle), table(self.read), table(self.write));
        let (rl, wl) = (table(self.read_lat), table(self.write_lat));
        let (queue, reads, writes) = (table(self.queue), table(self.reads), table(self.writes));
        for d in &self.drives {
            let n = d.number;
            let letter = letters.get(&n).filter(|l| !l.is_empty());
            let title = match letter {
                Some(l) => format!("{} ({l})", d.model),
                None => d.model.clone(),
            };
            let mut g = Group::new(format!("drive:{n:02}"), title, '\u{EDA2}', 30 + n);
            let mut push = |name: &str, t: &HashMap<u32, f64>, unit, f: fn(f64) -> f64| {
                g.readings
                    .extend(maybe(name, t.get(&n).map(|v| f(*v)), unit));
            };
            push("Active time", &idle, Unit::Percent, |v| {
                (100.0 - v).clamp(0.0, 100.0)
            });
            push("Read speed", &read, Unit::BytesPerSec, |v| v);
            push("Write speed", &write, Unit::BytesPerSec, |v| v);
            push("Reads", &reads, Unit::PerSec, |v| v);
            push("Writes", &writes, Unit::PerSec, |v| v);
            push("Queue length", &queue, Unit::Count, |v| v);
            // A latency is the average over the interval's requests: none, and there is none.
            for (name, lat, rate) in [
                ("Read latency", &rl, &reads),
                ("Write latency", &wl, &writes),
            ] {
                if let Some(v) = lat.get(&n) {
                    let mut r = num(name, v * 1000.0, Unit::Ms);
                    if rate.get(&n).is_none_or(|r| *r <= 0.0) {
                        r.value = Value::Idle(Unit::Ms);
                    }
                    g.push(r);
                }
            }
            out.push(g);
        }
    }
}

const NVIDIA: u32 = 0x10DE;
/// What NVML has no documented figure for.
const NOT_PUBLISHED: &str =
    "NVIDIA's driver doesn't tell ordinary programs; HWiNFO's shared memory does";

impl Gpu {
    fn read(&mut self, q: &Query, out: &mut Vec<Group>) {
        let wddm: Vec<gpu::Wddm> = self.adapters.iter().map(|a| a.read()).collect();
        let mut nvidia_at = self
            .adapters
            .iter()
            .enumerate()
            .filter(|(_, a)| a.vendor == NVIDIA)
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
            .into_iter();
        if let Some(n) = &self.nvml {
            for (i, card) in n.cards().enumerate() {
                let traffic = self.n.is_multiple_of(4);
                let Some(mut r) = n.read(i, traffic) else {
                    continue;
                };
                if traffic {
                    self.pcie.insert(i, (r.pcie_tx, r.pcie_rx));
                } else if let Some(p) = self.pcie.get(&i) {
                    (r.pcie_tx, r.pcie_rx) = *p;
                }
                let k = nvidia_at.next().and_then(|k| wddm.get(k)).copied();
                out.push(nvidia(i, card, &r, k.unwrap_or_default()));
            }
        }
        self.n = self.n.wrapping_add(1);
        let engines: Vec<(String, f64)> = self.engines.map(|c| q.array(c)).unwrap_or_default();
        for (i, a) in self.adapters.iter().enumerate() {
            if a.vendor == NVIDIA && self.nvml.is_some() {
                continue;
            }
            let w = &wddm[i];
            let mut g = Group::new(format!("gpu:x{i}"), a.name.clone(), '\u{F211}', 25);
            let luid = a.counter_luid();
            let load: f64 = engines
                .iter()
                .filter(|(n, _)| n.contains(&luid))
                .map(|(_, v)| v)
                .sum();
            g.push(num("3D load", load.min(100.0), Unit::Percent));
            match w.temp_c {
                Some(t) => g.push(temp("Temperature", t as f64, 70.0, 85.0)),
                None => g.push(missing(
                    "Temperature",
                    "this card's driver doesn't report it to Windows",
                )),
            }
            for (n, v, u) in [
                ("Core clock", w.core_mhz, Unit::Mhz),
                ("Memory clock", w.mem_mhz, Unit::Mhz),
                ("Core voltage", w.volts, Unit::Volt),
                ("Fan", w.fan_rpm.map(|v| v as f32), Unit::Rpm),
                ("Power, of the limit", w.power_pct, Unit::Percent),
            ] {
                g.readings.extend(maybe(n, v.map(f64::from), u));
            }
            out.push(g);
        }
        self.programs(q, out);
    }

    /// Who holds the video memory.
    fn programs(&mut self, q: &Query, out: &mut Vec<Group>) {
        let Some(c) = self.by_process else { return };
        let mut per: BTreeMap<u32, f64> = BTreeMap::new();
        for (n, v) in q.array(c) {
            if let Some(pid) = n
                .strip_prefix("pid_")
                .and_then(|r| r.split('_').next())
                .and_then(|p| p.parse().ok())
            {
                *per.entry(pid).or_default() += v;
            }
        }
        self.names.retain(|p, _| per.contains_key(p));
        let mut top: Vec<(u32, f64)> = per.into_iter().filter(|(_, v)| *v > 8e6).collect();
        top.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut g = Group::new("gpu-programs", "Video memory by program", '\u{F211}', 26);
        for (pid, v) in top.into_iter().take(8) {
            let name = self.names.entry(pid).or_insert_with(|| {
                crow_win32::process::image_path(pid)
                    .ok()
                    .map(|p| p.rsplit('\\').next().unwrap_or(&p).to_string())
                    .unwrap_or_else(|| "protected process".into())
            });
            g.push(num(format!("{name} ({pid})"), v, Unit::Bytes));
        }
        if !g.readings.is_empty() {
            out.push(g);
        }
    }
}

/// One NVIDIA card: NVML first, the graphics kernel for what it lacks.
fn nvidia(i: usize, card: &gpu::CardInfo, r: &gpu::Reading, w: gpu::Wddm) -> Group {
    let mut g = Group::new(
        format!("gpu:{i}"),
        card.name.clone(),
        '\u{F211}',
        20 + i as u32,
    );
    let mut add = |x: Option<Reading>| g.readings.extend(x);
    let n = |v: Option<u32>| v.map(f64::from);
    let f = |v: Option<f32>| v.map(f64::from);
    let hot = card.slowdown_c.map_or(88.0, |c| c as f32 - 8.0);
    add(r
        .temp_c
        .map(|t| temp("Temperature", t as f64, 70.0, hot.min(88.0))));
    add(Some(match r.memory_temp_c {
        Some(t) => temp("Memory temperature", t as f64, 85.0, 95.0),
        None => missing("Memory temperature", NOT_PUBLISHED),
    }));
    add(Some(missing("Hotspot temperature", NOT_PUBLISHED)));
    add(maybe("Power", f(r.power_w), Unit::Watt));
    add(maybe("Power limit", f(r.power_limit_w), Unit::Watt));
    add(maybe(
        "Power, of the limit",
        r.power_w
            .zip(r.power_limit_w)
            .filter(|(_, l)| *l > 0.0)
            .map(|(p, l)| (p / l * 100.0) as f64),
        Unit::Percent,
    ));
    add(Some(match w.volts {
        Some(v) => num("Core voltage", v as f64, Unit::Volt),
        None => missing("Core voltage", NOT_PUBLISHED),
    }));
    for (k, (pct, rpm)) in r.fans.iter().enumerate() {
        add(maybe(&format!("Fan {}", k + 1), n(*pct), Unit::Percent));
        add(maybe(&format!("Fan {} speed", k + 1), n(*rpm), Unit::Rpm));
    }
    if r.fans.iter().all(|f| f.1.is_none()) {
        add(maybe("Fan speed", n(w.fan_rpm), Unit::Rpm));
    }
    add(maybe("Load", n(r.load_pct), Unit::Percent));
    add(maybe(
        "Memory controller load",
        n(r.mem_load_pct),
        Unit::Percent,
    ));
    add(maybe("Video encoder load", n(r.encoder_pct), Unit::Percent));
    add(maybe("Video decoder load", n(r.decoder_pct), Unit::Percent));
    if let Some((s, fps, lat)) = r.encoder.filter(|e| e.0 > 0) {
        add(Some(num("Encoder sessions", s as f64, Unit::Count)));
        add(Some(num("Encoder frames", fps as f64, Unit::PerSec)));
        add(Some(num("Encoder latency", lat as f64 / 1000.0, Unit::Ms)));
    }
    add(maybe("Core clock", n(r.graphics_mhz), Unit::Mhz));
    add(maybe("Shader clock", n(r.sm_mhz), Unit::Mhz));
    add(maybe("Memory clock", n(r.mem_mhz), Unit::Mhz));
    add(maybe("Video clock", n(r.video_mhz), Unit::Mhz));
    add(r
        .reasons
        .map(|b| text("Clocks held by", gpu::reasons_text(b))));
    add(r.pstate.map(|p| text("Performance state", format!("P{p}"))));
    if let Some((used, total)) = r.memory {
        add(Some(num("Video memory in use", used as f64, Unit::Bytes)));
        add(Some(num(
            "Video memory load",
            used as f64 / total.max(1) as f64 * 100.0,
            Unit::Percent,
        )));
    }
    add(maybe(
        "PCIe sent by the card",
        n(r.pcie_tx).map(|v| v * 1024.0),
        Unit::BytesPerSec,
    ));
    add(maybe(
        "PCIe received by the card",
        n(r.pcie_rx).map(|v| v * 1024.0),
        Unit::BytesPerSec,
    ));
    add(r.pcie_gen.zip(r.pcie_width).map(|(a, b)| {
        text(
            "PCIe link",
            match (card.pcie_max_gen, card.pcie_max_width) {
                (Some(x), Some(y)) if (x, y) != (a, b) => {
                    format!("{a}.0 x{b} now (up to {x}.0 x{y})")
                }
                _ => format!("{a}.0 x{b}"),
            },
        )
    }));
    add(maybe(
        "PCIe errors replayed",
        n(r.pcie_replays),
        Unit::Count,
    ));
    for (name, v) in [
        ("Highest core clock", card.max_graphics_mhz),
        ("Highest memory clock", card.max_mem_mhz),
    ] {
        add(v.map(|v| text(name, Unit::Mhz.format(v as f64))));
    }
    add(card
        .power_min_w
        .zip(card.power_max_w)
        .map(|(a, b)| text("Power limit range", format!("{a:.0} to {b:.0} W"))));
    add(card
        .slowdown_c
        .zip(card.shutdown_c)
        .map(|(a, b)| text("Slows down / shuts down at", format!("{a} / {b} °C"))));
    add(card
        .cores
        .map(|c| text("CUDA cores", crate::chrome::fmt_int(c as u64))));
    add(card.driver.clone().map(|d| text("Driver", d)));
    add(card.vbios.clone().map(|d| text("Video BIOS", d)));
    g
}

impl Net {
    fn read(&mut self, out: &mut Vec<Group>) {
        let now = net::interfaces();
        let secs = self.at.elapsed().as_secs_f64().max(0.05);
        self.at = Instant::now();
        for (i, n) in now.iter().enumerate() {
            let mut g = Group::new(
                format!("net:{}", n.alias),
                format!("{} ({})", n.alias, n.description),
                if n.wireless { '\u{E701}' } else { '\u{E839}' },
                60 + i as u32,
            );
            if let Some(l) = self.last.get(&n.alias) {
                let rate = |a: u64, b: u64| a.saturating_sub(b) as f64 / secs;
                let (down, up) = (
                    rate(n.in_bytes, l.in_bytes) * 8.0,
                    rate(n.out_bytes, l.out_bytes) * 8.0,
                );
                g.push(num("Receiving", down, Unit::BitsPerSec));
                g.push(num("Sending", up, Unit::BitsPerSec));
                if n.receive_speed > 0 {
                    g.push(num(
                        "Link used",
                        (down.max(up) / n.receive_speed as f64 * 100.0).min(100.0),
                        Unit::Percent,
                    ));
                }
                g.push(num(
                    "Packets received",
                    rate(n.in_packets, l.in_packets),
                    Unit::PerSec,
                ));
                g.push(num(
                    "Packets sent",
                    rate(n.out_packets, l.out_packets),
                    Unit::PerSec,
                ));
            }
            g.push(num(
                "Errors",
                (n.in_errors + n.out_errors) as f64,
                Unit::Count,
            ));
            g.push(num(
                "Packets dropped",
                (n.in_discards + n.out_discards) as f64,
                Unit::Count,
            ));
            g.push(num("Received in all", n.in_bytes as f64, Unit::Bytes));
            g.push(num("Sent in all", n.out_bytes as f64, Unit::Bytes));
            g.push(text(
                "Link speed",
                crow_win32::adapters::speed_text(n.receive_speed),
            ));
            out.push(g);
        }
        self.last = now.into_iter().map(|i| (i.alias.clone(), i)).collect();
    }
}

/// How hot is hot for a sensor another program names.
pub(super) fn heat_of(name: &str, device: &str) -> (f32, f32) {
    let t = format!("{name} {device}").to_lowercase();
    let any = |w: &[&str]| w.iter().any(|w| t.contains(w));
    if any(&["drive", "ssd", "hdd", "nvme", "s.m.a.r.t"]) {
        (50.0, 65.0)
    } else if any(&["cpu", "core", "tctl", "ccd", "vrm", "hot spot", "hotspot"]) {
        (75.0, 90.0)
    } else {
        (70.0, 85.0)
    }
}

/// One group per device of every program that shares its sensors.
fn shared_groups(out: &mut Vec<Group>) {
    let mut groups: Vec<Group> = Vec::new();
    for r in shared::read_all() {
        let key = format!("other:{}:{}", r.source, r.device);
        let g = match groups.iter_mut().position(|g| g.key == key) {
            Some(i) => &mut groups[i],
            None => {
                let title = if r.device == r.source {
                    r.source.to_string()
                } else {
                    format!("{} (from {})", r.device, r.source)
                };
                groups.push(Group::new(key, title, '\u{E9D9}', 80 + groups.len() as u32));
                groups.last_mut().expect("just pushed")
            }
        };
        let unit = Unit::named(&r.unit);
        // The name is the key of a row: a second one of the same name gets a number.
        let mut name = r.name.clone();
        let mut k = 2;
        while g.readings.iter().any(|x| x.name == name) {
            name = format!("{} ({k})", r.name);
            k += 1;
        }
        if unit == Unit::Plain && !r.unit.is_empty() {
            name.push_str(&format!(" [{}]", r.unit));
        }
        let mut x = num(name, r.value, unit);
        if unit == Unit::Celsius {
            x.heat = Some(heat_of(&r.name, &r.device));
        }
        g.push(x);
    }
    if groups.is_empty() {
        let mut g = Group::new("other", "Processor and board sensors", '\u{E9D9}', 80);
        g.push(missing("Processor temperatures and voltages", NEEDS_DRIVER));
        g.push(missing(
            "Board temperatures, voltages and fans",
            NEEDS_DRIVER,
        ));
        groups.push(g);
    }
    out.extend(groups);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_read_as_words() {
        let m = |n| meter_name(n);
        assert_eq!(m("RAPL_Package0_PKG").as_deref(), Some("Package power"));
        assert_eq!(
            m("RAPL_Package0_Core3_CORE").as_deref(),
            Some("Core 3 power")
        );
        assert_eq!(
            m("RAPL_Package1_DRAM").as_deref(),
            Some("Memory power (package 1)")
        );
        assert_eq!(m("_Total"), None);
    }

    #[test]
    fn disks_read_with_their_letters() {
        assert_eq!(disk_instance("2 C: D:"), Some((2, "C: D:".into())));
        assert_eq!(disk_instance("5"), Some((5, String::new())));
        assert_eq!(disk_instance("_Total"), None);
    }

    #[test]
    fn reads_this_pc() {
        let mut f = Fast::open(scope::ALL);
        std::thread::sleep(SETTLE);
        let g = f.read();
        // What a reading costs: the time, and the processor time all of it takes.
        let me = crow_win32::procs::Proc::open(std::process::id()).unwrap();
        let cpu = || me.times().map_or(0, |t| t.1) as f64 / 1e4;
        let (c, t) = (cpu(), Instant::now());
        for _ in 0..8 {
            f.read();
        }
        eprintln!(
            "a reading: {:.1} ms, {:.1} ms of processor time",
            t.elapsed().as_secs_f64() * 125.0,
            (cpu() - c) / 8.0
        );
        assert!(g.iter().any(|g| g.key == "cpu" && !g.readings.is_empty()));
        assert!(g.iter().any(|g| g.key == "memory"));
        // Names are the rows' keys: no two alike in one group.
        for g in &g {
            let mut names: Vec<&str> = g.readings.iter().map(|r| r.name.as_str()).collect();
            names.sort();
            let n = names.len();
            names.dedup();
            assert_eq!(names.len(), n, "{}", g.key);
        }
    }
}
