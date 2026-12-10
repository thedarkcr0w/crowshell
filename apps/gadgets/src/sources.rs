//! Where the meters' figures come from ([`crate::live`]). What is quick is read at every tick
//! (under a millisecond in all); what isn't has a thread and a pace of its own, and a tick
//! gets what it read last.

use std::collections::HashMap;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_fans::backend::{Backend, Wanted};
use crow_peripherals::{Info, batteries};
use crow_win32::hw::gpu::{Adapter, Nvml};
use crow_win32::hw::{drive, gpu, net, shared};
use crow_win32::perflib::Counter;
use crow_win32::{adapters, clock, files, netlist, procs, sysinfo};

use crate::live::{CPU_HEAT, Card, Disk, Heat, Memory, Net, Now, Pc, Program, Turn, bits};

/// Private arguments this program starts itself with, for what would stay in memory here
/// otherwise: the batteries of what is connected, and what power graphics cards are made for.
pub const BATTERIES: &str = "--batteries";
pub const CARD_POWER: &str = "--card-power";

/// `CREATE_NO_WINDOW`: no console of its own (debug builds are console programs).
const NO_WINDOW: u32 = 0x0800_0000;
/// Rates over a longer time than this say nothing about now.
const STALE: Duration = Duration::from_secs(20);
/// Adapters and drives come and go: looked for this often.
const LOOK: Duration = Duration::from_secs(30);
/// Reading the processor's power takes the driver 6 ms.
const POWER_EVERY: Duration = Duration::from_secs(5);
/// Nobody is at the PC after so long without a key or a movement: mice are left asleep.
const AWAY: Duration = Duration::from_secs(3 * 60);
/// A device that doesn't answer keeps the helper no longer than this.
const PATIENCE: Duration = Duration::from_secs(8);

/// What has been running on a graphics card: its engines for drawing and computing.
const ENGINES: [&str; 5] = [
    "engtype_3D",
    "engtype_Compute_0",
    "engtype_Compute_1",
    "engtype_Compute",
    "engtype_Cuda",
];

/// Counters, opened together once: finding them takes 40 ms.
struct Counters {
    cores: Option<Counter>,
    mhz: Option<Counter>,
    power: Option<Counter>,
    engines: Option<Counter>,
    video_memory: Option<Counter>,
}

impl Counters {
    fn open() -> Self {
        let [cores, mhz, power, engines, video_memory] = Counter::open([
            ("Processor Information", "% Processor Time"),
            ("Processor Information", "Actual Frequency"),
            ("Energy Meter", "Power"),
            ("GPU Engine", "Utilization Percentage"),
            ("GPU Adapter Memory", "Dedicated Usage"),
        ]);
        Self {
            cores,
            mhz,
            power,
            engines,
            video_memory,
        }
    }
}

/// Something that is looked for now and then.
struct Seldom<T> {
    at: Option<Instant>,
    it: T,
}

impl<T: Default> Default for Seldom<T> {
    fn default() -> Self {
        Self {
            at: None,
            it: T::default(),
        }
    }
}

impl<T> Seldom<T> {
    fn get(&mut self, every: Duration, look: impl FnOnce() -> T) -> &mut T {
        if self.at.is_none_or(|t| t.elapsed() >= every) {
            self.at = Some(Instant::now());
            self.it = look();
        }
        &mut self.it
    }
}

#[derive(Default)]
struct Names {
    /// Of a process, what program it is.
    of: HashMap<(u32, u64), Arc<str>>,
    /// What a program calls itself.
    called: HashMap<Arc<str>, Arc<str>>,
}

#[derive(Default)]
pub struct Sources {
    at: Option<Instant>,
    bits: u32,
    counters: Option<Counters>,
    times: Option<(u64, u64)>,
    watts: Seldom<Option<f32>>,
    card: Seldom<Option<Adapter>>,
    letters: Seldom<Vec<char>>,
    disks: HashMap<char, drive::Activity>,
    adapters: Seldom<Vec<net::Interface>>,
    traffic: HashMap<u64, (u64, u64, Instant)>,
    /// Processor time and bytes of each process.
    processes: HashMap<(u32, u64), (u64, u64)>,
    names: Names,
    processors: u32,
    slow: Option<Slow>,
}

/// The fixed drives there are.
pub fn letters() -> Vec<char> {
    ('A'..='Z')
        .filter(|l| files::is_on_fixed_drive(&format!("{l}:\\")))
        .collect()
}

/// "pid_1234_luid_0x00000000_0x000142E5_phys_0_eng_2_engtype_3D": the process and the engine.
fn engine(name: &str, luid: &str) -> Option<(u32, u32)> {
    let (pid, rest) = name.strip_prefix("pid_")?.split_once("_luid_")?;
    let rest = rest.strip_prefix(luid)?;
    let (_, eng) = rest.split_once("_eng_")?;
    let (eng, _) = eng.split_once('_')?;
    Some((pid.parse().ok()?, eng.parse().ok()?))
}

impl Sources {
    /// Reads what is wanted. `false`: only where rates start from.
    pub fn read(&mut self, wanted: u32) -> (Now, bool) {
        let before = self.at.filter(|t| t.elapsed() < STALE);
        // Rates that nobody wanted before have nothing to start from yet.
        let fresh = wanted & bits::RATES & !self.bits != 0;
        let whole = wanted & bits::RATES == 0 || (before.is_some() && !fresh);
        if before.is_none() {
            self.bits = 0;
        }
        self.bits |= wanted;
        let seconds = before.map_or(0.0, |t| t.elapsed().as_secs_f64());
        self.at = Some(Instant::now());
        let on = |b: u32| wanted & b != 0;
        let mut now = Now::default();

        use bits::*;
        if on(CORES | CLOCK | CPU_POWER | GPU | PROGRAMS_GPU) && self.counters.is_none() {
            self.counters = Some(Counters::open());
        }
        if on(CPU) {
            now.cpu = self.cpu();
        }
        if on(MEMORY) {
            now.memory = memory();
        }
        let mut by_process = HashMap::new();
        if let Some(c) = &mut self.counters {
            if on(CORES)
                && let Some(c) = &mut c.cores
            {
                now.cores = cores(c);
            }
            if on(CLOCK)
                && let Some(c) = &mut c.mhz
            {
                c.read(&["_Total"], |_, v| now.mhz = Some(v as f32));
            }
            if on(CPU_POWER)
                && let Some(c) = &mut c.power
            {
                let read = || {
                    let mut mw = None;
                    c.read(&["_PKG"], |_, v| mw = Some(mw.unwrap_or(0.0) + v));
                    mw.map(|v| (v / 1000.0) as f32)
                };
                now.cpu_watts = *self.watts.get(POWER_EVERY, read);
            }
            if on(GPU | PROGRAMS_GPU) {
                let card = self.card.get(LOOK * 10, || {
                    gpu::adapters().into_iter().max_by_key(|a| a.vram)
                });
                if let Some(card) = card {
                    now.gpu = Some(read_card(card, c, &mut by_process));
                }
            }
        }
        if on(DISKS | SPACE) {
            now.disks = self.disks();
        }
        if on(NETWORK) {
            now.nets = self.nets();
        }
        if on(PROGRAMS) {
            now.programs = self.programs(seconds, on(PROGRAMS_DISK), &by_process);
        }
        if on(PC) {
            now.uptime = procs::uptime_ms() / 1000;
        }
        self.slow(wanted, &mut now);
        (now, whole)
    }

    fn cpu(&mut self) -> Option<f32> {
        let now = procs::system_times();
        let before = core::mem::replace(&mut self.times, now)?;
        let now = now?;
        let idle = now.0.saturating_sub(before.0) as f32;
        let busy = now.1.saturating_sub(before.1) as f32;
        (idle + busy > 0.0).then(|| busy * 100.0 / (idle + busy))
    }

    fn disks(&mut self) -> Vec<Disk> {
        let letters = self.letters.get(LOOK, letters).clone();
        let mut out = Vec::new();
        for letter in letters {
            let mut d = Disk {
                letter,
                ..Default::default()
            };
            if let Some(a) = drive::activity(letter) {
                let before = self.disks.insert(letter, a);
                if let Some((read, written, busy)) = before.and_then(|b| a.since(&b)) {
                    d.read = read;
                    d.written = written;
                    d.busy = (busy * 100.0) as f32;
                }
            }
            out.push(d);
        }
        out
    }

    fn nets(&mut self) -> Vec<Net> {
        let adapters = self.adapters.get(LOOK, net::interfaces);
        let mut out = Vec::new();
        for a in adapters {
            let Some((received, sent)) = net::traffic(a.luid) else {
                continue;
            };
            let at = Instant::now();
            let before = self.traffic.insert(a.luid, (received, sent, at));
            let rate = |now: u64, then: u64, t: Instant| {
                let s = at.duration_since(t).as_secs_f64();
                if s > 0.0 {
                    now.saturating_sub(then) as f64 / s
                } else {
                    0.0
                }
            };
            let (down, up) = before.map_or((0.0, 0.0), |(r, s, t)| {
                (rate(received, r, t), rate(sent, s, t))
            });
            out.push(Net {
                name: a.alias.clone(),
                down,
                up,
                received,
                sent,
                speed: a.receive_speed,
                ip: None,
            });
        }
        out
    }

    /// The programs that run, all processes of each together.
    fn programs(&mut self, seconds: f64, disk: bool, gpu: &HashMap<u32, f32>) -> Vec<Program> {
        if self.processors == 0 {
            self.processors = procs::processor_count().max(1);
        }
        let all = seconds * f64::from(self.processors) * 1e7;
        let mut out: HashMap<Arc<str>, Program> = HashMap::new();
        let mut now = HashMap::new();
        let mut names = HashMap::new();
        for pid in procs::ids().unwrap_or_default() {
            let Some(p) = procs::Proc::open(pid) else {
                continue;
            };
            let key = (pid, p.created);
            let path = match self.names.of.remove(&key) {
                Some(n) => n,
                None => match p.image_path() {
                    Some(path) => path.into(),
                    None => continue,
                },
            };
            names.insert(key, path.clone());
            let time = p.times().map_or(0, |t| t.1);
            let io = match disk {
                true => p.io().map_or(0, |(r, w, _)| r + w),
                false => 0,
            };
            let used = self.processes.get(&key);
            let (time_, io_) = used.copied().unwrap_or((time, io));
            now.insert(key, (time, io));
            let g = out.entry(path.clone()).or_insert_with(|| Program {
                path,
                ..Default::default()
            });
            g.memory += p.memory().map_or(0, |m| m.0);
            g.gpu += gpu.get(&pid).copied().unwrap_or(0.0);
            if seconds > 0.0 {
                g.cpu += (time.saturating_sub(time_) as f64 * 100.0 / all) as f32;
                g.disk += io.saturating_sub(io_) as f64 / seconds;
            }
        }
        self.processes = now;
        self.names.of = names;
        let called = &mut self.names.called;
        out.into_values()
            .map(|mut p| {
                let name = called
                    .entry(p.path.clone())
                    .or_insert_with(|| name_of(&p.path));
                p.name = name.clone();
                p
            })
            .collect()
    }

    /// What the slow thread read last; it is told what to read again.
    fn slow(&mut self, wanted: u32, now: &mut Now) {
        let slowly: u32 = JOBS.iter().map(|(b, _)| b).fold(0, |a, b| a | b);
        if wanted & slowly == 0 {
            return;
        }
        if self.slow.is_none() {
            self.slow = Slow::start();
        }
        let Some(slow) = &mut self.slow else { return };
        slow.ask(wanted);
        let Ok(r) = slow.read.lock() else { return };
        now.heat.clone_from(&r.heat);
        now.fans.clone_from(&r.fans);
        now.today = r.today;
        now.ping = r.ping;
        now.batteries.clone_from(&r.batteries);
        now.pc.clone_from(&r.pc);
        for d in &mut now.disks {
            let here = r.spaces.iter().find(|s| s.0 == d.letter);
            if let Some((_, label, space)) = here {
                d.label.clone_from(label);
                d.space = *space;
            }
            let warm = r.drives.iter().find(|s| s.0 == d.letter);
            d.celsius = warm.map(|w| w.1);
        }
        for n in &mut now.nets {
            let here = r.addresses.iter().find(|a| a.0 == n.name);
            n.ip = here.map(|a| a.1.clone());
        }
        if let Some(g) = &mut now.gpu
            && let Some((_, made_for)) = r.card_power.iter().find(|(n, _)| *n == g.name)
        {
            g.watts = g.power.map(|p| p * made_for / 100.0);
        }
    }
}

/// What a program calls itself, or the name of its file.
fn name_of(path: &str) -> Arc<str> {
    let file = std::path::Path::new(path).file_stem();
    crow_win32::process::file_description(path)
        .filter(|d| !d.trim().is_empty())
        .or_else(|| file.map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_default()
        .into()
}

fn memory() -> Option<Memory> {
    let m = procs::memory()?;
    let p = procs::performance().unwrap_or_default();
    Some(Memory {
        used: m.total.saturating_sub(m.available),
        total: m.total,
        cached: p.cache,
        committed: p.commit_total,
        limit: p.commit_limit,
    })
}

/// Each processor's load, in order.
fn cores(c: &mut Counter) -> Vec<f32> {
    let mut v: Vec<((u32, u32), f32)> = Vec::new();
    c.read(&[""], |name, load| {
        if let Some((g, n)) = name.split_once(',')
            && let (Ok(g), Ok(n)) = (g.parse(), n.parse())
        {
            v.push(((g, n), load.clamp(0.0, 100.0) as f32));
        }
    });
    v.sort_by_key(|(at, _)| *at);
    v.into_iter().map(|(_, l)| l).collect()
}

fn read_card(card: &Adapter, c: &mut Counters, by_process: &mut HashMap<u32, f32>) -> Card {
    let luid = card.counter_luid();
    let load = c.engines.as_mut().and_then(|e| {
        let mut engines: HashMap<u32, f64> = HashMap::new();
        e.read(&ENGINES, |name, v| {
            if v > 0.0
                && let Some((pid, eng)) = engine(name, &luid)
            {
                *engines.entry(eng).or_default() += v;
                *by_process.entry(pid).or_default() += v as f32;
            }
        })
        .then(|| engines.values().copied().fold(0.0, f64::max).min(100.0) as f32)
    });
    let mut used = None;
    if let Some(m) = &mut c.video_memory {
        m.read(&[""], |name, v| {
            if name.contains(&luid) {
                used = Some(v as u64);
            }
        });
    }
    let w = card.read();
    Card {
        name: card.name.clone(),
        load,
        used,
        total: card.vram,
        celsius: w.temp_c,
        rpm: w.fan_rpm,
        power: w.power_pct,
        watts: None,
        mhz: w.core_mhz,
        memory_mhz: w.mem_mhz,
    }
}

/// What the slow thread reads for whom, and how often.
const JOBS: [(u32, Duration); 10] = [
    (bits::PC, Duration::from_secs(3600)),
    (bits::GPU, Duration::from_secs(24 * 3600)),
    (bits::SPACE, Duration::from_secs(60)),
    (bits::DISK_HEAT, Duration::from_secs(60)),
    // Costs WMI's host 18 ms each time, on Gigabyte's boards.
    (bits::HEAT, Duration::from_secs(15)),
    (bits::FANS, Duration::from_secs(30)),
    (bits::NETWORK, Duration::from_secs(60)),
    (bits::TODAY, Duration::from_secs(300)),
    (bits::PING, Duration::from_secs(5)),
    (bits::BATTERIES, Duration::from_secs(600)),
];

/// A drive, what it is called, and (free, all) of its space.
type Space = (char, String, Option<(u64, u64)>);

#[derive(Default)]
struct Read {
    heat: Vec<Heat>,
    fans: Vec<Turn>,
    today: Option<(u64, u64)>,
    ping: Option<Option<f64>>,
    batteries: Option<Vec<Info>>,
    pc: Pc,
    spaces: Vec<Space>,
    drives: Vec<(char, f32)>,
    addresses: Vec<(String, String)>,
    card_power: Vec<(String, f32)>,
}

struct Slow {
    ask: Sender<u32>,
    read: Arc<Mutex<Read>>,
    asked: HashMap<u32, Instant>,
}

impl Slow {
    fn start() -> Option<Self> {
        let (ask, asked) = channel();
        let read: Arc<Mutex<Read>> = Default::default();
        let to = read.clone();
        std::thread::Builder::new()
            .name("slow meters".into())
            .spawn(move || slowly(&asked, &to))
            .inspect_err(|e| eprintln!("slow meters: {e}"))
            .ok()?;
        Some(Self {
            ask,
            read,
            asked: HashMap::new(),
        })
    }

    fn ask(&mut self, wanted: u32) {
        let mut due = 0;
        for (bit, every) in JOBS {
            let rested = self.asked.get(&bit).is_none_or(|t| t.elapsed() >= every);
            if wanted & bit == 0 || !rested {
                continue;
            }
            let away = || crow_win32::input::idle().is_none_or(|t| t > AWAY);
            if bit == bits::BATTERIES && away() {
                continue;
            }
            self.asked.insert(bit, Instant::now());
            due |= bit;
        }
        if due != 0 {
            let _ = self.ask.send(due);
        }
    }
}

/// The slow thread.
fn slowly(asked: &Receiver<u32>, to: &Mutex<Read>) {
    let _com = crow_win32::com::init_mta();
    let mut board = Board::default();
    let mut gateway = None;
    let mut solid: Option<Vec<(char, u32)>> = None;
    for due in asked {
        let put = |f: &mut dyn FnMut(&mut Read)| {
            if let Ok(mut r) = to.lock() {
                f(&mut r);
            }
        };
        let on = |bit: u32| due & bit != 0;
        if on(bits::PC) {
            let pc = pc();
            put(&mut |r| r.pc = pc.clone());
        }
        if on(bits::NETWORK) {
            let all = adapters::list();
            let up = || all.iter().filter(|a| a.up);
            gateway = up().flat_map(|a| &a.gateways).find_map(|g| match g {
                std::net::IpAddr::V4(g) => Some(*g),
                std::net::IpAddr::V6(_) => None,
            });
            let own: Vec<_> = up()
                .filter_map(|a| Some((a.name.clone(), a.ipv4.first()?.to_string())))
                .collect();
            put(&mut |r| r.addresses.clone_from(&own));
        }
        if on(bits::SPACE) {
            let spaces: Vec<_> = letters()
                .into_iter()
                .map(|l| {
                    let root = format!("{l}:\\");
                    (l, label(&root), files::free_space(&root))
                })
                .collect();
            put(&mut |r| r.spaces.clone_from(&spaces));
        }
        if on(bits::DISK_HEAT) {
            let drives = solid.get_or_insert_with(|| {
                let moving: Vec<u32> = drive::list()
                    .iter()
                    .filter(|d| d.spinning != Some(false))
                    .map(|d| d.number)
                    .collect();
                let numbered = letters().into_iter();
                numbered
                    .filter_map(|l| Some((l, drive::number_of(l)?)))
                    .filter(|(_, n)| !moving.contains(n))
                    .collect()
            });
            let mut known: HashMap<u32, Option<f32>> = HashMap::new();
            let warm: Vec<(char, f32)> = drives
                .iter()
                .filter_map(|(l, n)| {
                    let t = known.entry(*n).or_insert_with(|| {
                        let t = drive::temperatures(*n)?;
                        t.sensors.first().map(|t| f32::from(*t))
                    });
                    Some((*l, (*t)?))
                })
                .collect();
            put(&mut |r| r.drives.clone_from(&warm));
        }
        if on(bits::HEAT | bits::FANS) {
            let (heat, fans) = board.read(on(bits::FANS));
            put(&mut |r| {
                r.heat.clone_from(&heat);
                if let Some(f) = &fans {
                    r.fans.clone_from(f);
                }
            });
        }
        if on(bits::TODAY) {
            let t = clock::now();
            let since = i64::from(t.hour()) * 3600 + i64::from(t.minute()) * 60;
            let since = since + i64::from(t.second());
            let all = netlist::usage_since(since.max(60)).ok();
            let sum = all.map(|v| {
                v.iter()
                    .fold((0, 0), |(d, u), n| (d + n.received, u + n.sent))
            });
            put(&mut |r| r.today = sum);
        }
        if on(bits::PING)
            && let Some(g) = gateway
        {
            let ms = net::ping(g, 400);
            put(&mut |r| r.ping = Some(ms));
        }
        if on(bits::BATTERIES) {
            let all = helper(BATTERIES).map(|t| batteries::parse(&t));
            put(&mut |r| r.batteries.clone_from(&all));
        }
        if on(bits::GPU) {
            let all = helper(CARD_POWER).unwrap_or_default();
            let all: Vec<(String, f32)> = all
                .lines()
                .filter_map(|l| {
                    let (watts, name) = l.split_once('\t')?;
                    Some((name.to_string(), watts.parse().ok()?))
                })
                .collect();
            put(&mut |r| r.card_power.clone_from(&all));
        }
    }
}

/// What a drive's owner calls it: "Games" of "Games (D:)".
fn label(root: &str) -> String {
    let name = files::display_name(root).unwrap_or_default();
    let name = name.rsplit_once(" (").map_or(name.as_str(), |(n, _)| n);
    name.to_string()
}

fn pc() -> Pc {
    let os = sysinfo::os();
    let gpu = sysinfo::gpus().into_iter().max_by_key(|g| g.vram);
    Pc {
        name: sysinfo::device_name(),
        windows: format!("{} {}", os.name, os.version).trim().to_string(),
        cpu: short(&sysinfo::cpu().name),
        gpu: gpu.map(|g| short(&g.name)).unwrap_or_default(),
        board: sysinfo::board().board,
    }
}

/// "AMD Ryzen 7 9800X3D 8-Core Processor": "Ryzen 7 9800X3D".
pub fn short(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let name = name.split(" @ ").next().unwrap_or_default();
    let drop = |w: &&str| {
        let l = w.to_lowercase();
        !["amd", "intel", "nvidia", "geforce", "processor", "cpu"].contains(&l.as_str())
            && !l.ends_with("-core")
    };
    let v: Vec<&str> = name.split_whitespace().filter(drop).collect();
    v.join(" ")
}

/// What the board, and programs that read it, say is warm.
#[derive(Default)]
struct Board {
    chips: Vec<Box<dyn Backend>>,
    tried: Option<Instant>,
    /// As it was read last.
    heat: Vec<Heat>,
}

impl Board {
    fn read(&mut self, whole: bool) -> (Vec<Heat>, Option<Vec<Turn>>) {
        // What HWiNFO and others share costs nothing.
        let mut heat = from_others();
        let known = heat.iter().any(|h| h.id == CPU_HEAT);
        if known && !whole {
            return (heat, None);
        }
        let again = self
            .tried
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(600));
        if self.chips.is_empty() && again {
            self.tried = Some(Instant::now());
            self.chips = crow_fans::backend::board();
        }
        let mut fans = Vec::new();
        for b in &mut self.chips {
            let r = match whole {
                true => b.read(),
                false => b.read_wanted(&Wanted::default()),
            };
            let Ok(r) = r else { continue };
            for (f, now) in b.fans().iter().zip(&r.fans) {
                if let Some(rpm) = now.rpm {
                    fans.push(Turn {
                        id: format!("fan:{}", f.id),
                        name: f.name.clone(),
                        rpm,
                        percent: now.percent,
                    });
                }
            }
            for t in r.temps {
                let Some(celsius) = t.value else { continue };
                let name = t.name.trim_end_matches(" (board)").to_string();
                let cpu = name.to_lowercase() == "cpu" && !known;
                let id = match cpu {
                    true => CPU_HEAT.into(),
                    false => format!("board:{}", t.id),
                };
                let name = if cpu { "Processor".into() } else { name };
                heat.push(Heat { id, name, celsius });
            }
        }
        // A quick reading has only some of them: the others as they were.
        if !whole {
            for h in &self.heat {
                if !heat.iter().any(|n| n.id == h.id) {
                    heat.push(h.clone());
                }
            }
        }
        heat.sort_by(|a, b| a.id.cmp(&b.id));
        self.heat.clone_from(&heat);
        (heat, whole.then_some(fans))
    }
}

/// Temperatures other programs have read already.
fn from_others() -> Vec<Heat> {
    let mut out: Vec<Heat> = Vec::new();
    for r in shared::read_all() {
        if !r.unit.ends_with('C') {
            continue;
        }
        let name = r.name.to_lowercase();
        let cpu = name.contains("tctl")
            || name.starts_with("cpu package")
            || name.starts_with("cpu temperature");
        let there = out.iter().any(|h| h.id == CPU_HEAT);
        let (id, name) = match cpu && !there {
            true => (CPU_HEAT.to_string(), "Processor".to_string()),
            false => (format!("{}:{}:{}", r.source, r.device, r.name), r.name),
        };
        out.push(Heat {
            id,
            name,
            celsius: r.value as f32,
        });
    }
    out
}

/// Starts this program for one thing, and gets what it prints.
fn helper(what: &str) -> Option<String> {
    let out = Command::new(std::env::current_exe().ok()?)
        .arg(what)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(NO_WINDOW)
        .output()
        .inspect_err(|e| eprintln!("{what}: {e}"))
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What the helper does: the batteries.
pub fn print_batteries() {
    let _ = std::thread::Builder::new()
        .name("patience".into())
        .spawn(|| {
            std::thread::sleep(PATIENCE);
            crow_win32::process::exit_now(1);
        });
    let _com = crow_win32::com::init_mta();
    print(&batteries::write(&batteries::read()));
}

/// And what power NVIDIA's cards are made for: NVML, which tells, takes 19 MB for good.
pub fn print_card_power() {
    let Some(nvml) = Nvml::open() else { return };
    let mut out = String::new();
    for c in nvml.cards() {
        if let Some(w) = c.power_default_w {
            out.push_str(&format!("{w}\t{}\n", c.name));
        }
    }
    print(&out);
}

fn print(text: &str) {
    // Nobody may be left to read it.
    let _ = std::io::stdout().lock().write_all(text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_belong_to_a_card() {
        let luid = "0x00000000_0x000142E5";
        let name = "pid_1234_luid_0x00000000_0x000142E5_phys_0_eng_2_engtype_3D";
        assert_eq!(engine(name, luid), Some((1234, 2)));
        assert_eq!(engine(name, "0x00000000_0x00016127"), None);
        assert_eq!(engine("nonsense", luid), None);
    }

    #[test]
    fn names_are_short() {
        assert_eq!(
            short("AMD Ryzen 7 9800X3D 8-Core Processor"),
            "Ryzen 7 9800X3D"
        );
        assert_eq!(
            short("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz"),
            "Core i7-9700K"
        );
        assert_eq!(short("NVIDIA GeForce RTX 4090"), "RTX 4090");
    }

    /// Reads only, for half a minute: what there is to see on this PC.
    #[test]
    #[ignore = "shows what this PC says"]
    fn shows_this_pc() {
        let mut s = Sources::default();
        let all = !(bits::BATTERIES | bits::PC);
        s.read(all);
        for _ in 0..4 {
            std::thread::sleep(Duration::from_secs(8));
            let t = Instant::now();
            let (mut now, _) = s.read(all);
            let took = t.elapsed();
            now.programs.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
            now.programs.truncate(4);
            println!("{took:?} {now:#?}");
        }
    }

    /// Reads only.
    #[test]
    fn rates_need_two_readings() {
        let mut s = Sources::default();
        let (_, whole) = s.read(bits::CPU | bits::MEMORY);
        assert!(!whole);
        std::thread::sleep(Duration::from_millis(60));
        let (now, whole) = s.read(bits::CPU | bits::MEMORY);
        assert!(whole && now.cpu.is_some_and(|c| (0.0..=100.0).contains(&c)));
        let m = now.memory.unwrap_or_default();
        assert!(m.used > 0 && m.used <= m.total);
        // Something that wasn't read before.
        assert!(!s.read(bits::DISKS).1);
        assert!(s.read(bits::MEMORY).1);
    }
}
