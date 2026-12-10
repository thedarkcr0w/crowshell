//! What takes long to read or rarely changes, on a worker of its own: drive health, what the
//! firmware says, what is plugged in, the router's round trip, LibreHardwareMonitor's sensors.
//! Each source has its own pace; a tick answers with the latest of all of them.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use crow_fans::backend::Backend;
use crow_win32::hw::drive::{self, Bus, Smart};
use crow_win32::hw::{cpu, firmware, monitor, net, smbios, usb, wmi};
use crow_win32::{adapters, power, sound};

use super::fast::heat_of;
use super::{Group, Unit, missing, num, scope, temp, text};

const HEALTH_EVERY: Duration = Duration::from_secs(10);
/// Hard disks answer SMART slowly, and their counts move in hours.
const ATA_EVERY: Duration = Duration::from_secs(300);
const PLUGGED_EVERY: Duration = Duration::from_secs(60);
const RETRY_WMI: Duration = Duration::from_secs(30);

pub struct Slow {
    scope: u32,
    /// What the firmware and the processor say: read once.
    fixed: Option<Vec<Group>>,
    health: Cached,
    ata: HashMap<u32, (Instant, Smart)>,
    plugged: Cached,
    gateways: Vec<(String, Ipv4Addr)>,
    monitor: Option<(wmi::Wmi, &'static str)>,
    monitor_try: Option<Instant>,
    board: Vec<Box<dyn Backend>>,
    board_try: Option<Instant>,
}

#[derive(Default)]
struct Cached {
    at: Option<Instant>,
    groups: Vec<Group>,
}

impl Cached {
    fn due(&self, every: Duration) -> bool {
        self.at.is_none_or(|t| t.elapsed() >= every)
    }

    fn set(&mut self, groups: Vec<Group>) {
        self.at = Some(Instant::now());
        self.groups = groups;
    }
}

impl Slow {
    pub fn open(scope: u32) -> Self {
        Self {
            scope,
            fixed: None,
            health: Cached::default(),
            ata: HashMap::new(),
            plugged: Cached::default(),
            gateways: Vec::new(),
            monitor: None,
            monitor_try: None,
            board: Vec::new(),
            board_try: None,
        }
    }

    pub fn read(&mut self) -> Vec<Group> {
        let on = |bit: u32| self.scope & bit != 0;
        let fixed = self.fixed.get_or_insert_with(|| fixed(self.scope)).clone();
        if self.health.due(HEALTH_EVERY) && on(scope::DISK) {
            self.health.set(drives(&mut self.ata));
        }
        if self.plugged.due(PLUGGED_EVERY) {
            let mut g = Vec::new();
            if on(scope::SYSTEM) {
                g.extend(displays());
                g.extend(audio());
                g.extend(usb_devices());
                g.extend(battery());
            }
            if on(scope::NET) {
                self.gateways = gateways();
                g.extend(addresses());
            }
            self.plugged.set(g);
        }
        let mut out = fixed;
        out.extend(self.health.groups.iter().cloned());
        out.extend(self.plugged.groups.iter().cloned());
        if on(scope::NET) {
            out.extend(self.round_trips());
        }
        if on(scope::OTHERS) {
            let others = self.hardware_monitor();
            if others.is_empty() {
                out.extend(self.board());
            }
            out.extend(others);
        }
        merge(out)
    }

    /// The round trip to each adapter's router. Never past it: no internet address is pinged.
    fn round_trips(&self) -> Vec<Group> {
        self.gateways
            .iter()
            .map(|(alias, ip)| {
                let mut g = Group::new(format!("net:{alias}"), "", '\u{E839}', 60);
                g.push(match net::ping(*ip, 400) {
                    Some(ms) => num("Round trip to the router", ms, Unit::Ms),
                    None => missing(
                        "Round trip to the router",
                        "the router doesn't answer pings",
                    ),
                });
                g
            })
            .collect()
    }

    /// The board's fans and temperatures, as Settings > Fans reads them: through PawnIO, when
    /// the user has installed it, or LibreHardwareMonitor's web server.
    fn board(&mut self) -> Vec<Group> {
        let retry = self.board_try.is_none_or(|t| t.elapsed() >= RETRY_WMI);
        if self.board.is_empty() && retry {
            self.board_try = Some(Instant::now());
            self.board = crow_fans::backend::board();
        }
        let mut out = Vec::new();
        let mut lost = false;
        for (i, b) in self.board.iter_mut().enumerate() {
            let Ok(r) = b.read() else {
                lost = true;
                continue;
            };
            let via = b.fans().first().map_or("the board", |f| f.via);
            let title = format!("Fans and temperatures (from {via})");
            let mut g = Group::new(format!("fans:{i}"), title, '\u{E9CA}', 80);
            for (f, now) in b.fans().iter().zip(&r.fans) {
                if let Some(rpm) = now.rpm {
                    g.push(num(f.name.clone(), f64::from(rpm), Unit::Rpm));
                }
                if let Some(p) = now.percent {
                    g.push(num(
                        format!("{} speed", f.name),
                        f64::from(p),
                        Unit::Percent,
                    ));
                }
            }
            for t in &r.temps {
                if let Some(v) = t.value {
                    let mut reading = num(t.name.clone(), f64::from(v), Unit::Celsius);
                    reading.heat = Some(heat_of(&t.name, ""));
                    g.push(reading);
                }
            }
            out.push(g);
        }
        if lost {
            self.board.clear(); // it closed
        }
        out
    }

    /// LibreHardwareMonitor or OpenHardwareMonitor, when one runs (they publish through WMI).
    fn hardware_monitor(&mut self) -> Vec<Group> {
        if self.monitor.is_none() {
            if self.monitor_try.is_some_and(|t| t.elapsed() < RETRY_WMI) {
                return Vec::new();
            }
            self.monitor_try = Some(Instant::now());
            self.monitor = [
                (r"root\LibreHardwareMonitor", "LibreHardwareMonitor"),
                (r"root\OpenHardwareMonitor", "OpenHardwareMonitor"),
            ]
            .into_iter()
            .find_map(|(ns, name)| wmi::Wmi::connect(ns).ok().map(|w| (w, name)));
        }
        let Some((w, source)) = &self.monitor else {
            return Vec::new();
        };
        let rows = w.query(
            "SELECT Name, SensorType, Value, Parent FROM Sensor",
            &["Name", "SensorType", "Value", "Parent"],
        );
        let devices = w.query(
            "SELECT Identifier, Name FROM Hardware",
            &["Identifier", "Name"],
        );
        let (Ok(rows), Ok(devices)) = (rows, devices) else {
            self.monitor = None; // it closed
            return Vec::new();
        };
        let mut out: Vec<Group> = Vec::new();
        for r in rows {
            let (Some(name), Some(kind), Some(v)) = (r[0].text(), r[1].text(), r[2].number())
            else {
                continue;
            };
            let parent = r[3].text().unwrap_or("");
            let device = devices
                .iter()
                .find(|d| d[0].text() == Some(parent))
                .and_then(|d| d[1].text())
                .unwrap_or(parent);
            let key = format!("other:{source}:{parent}");
            let i = out.iter().position(|g| g.key == key).unwrap_or_else(|| {
                out.push(Group::new(
                    key,
                    format!("{device} (from {source})"),
                    '\u{E9D9}',
                    90 + out.len() as u32,
                ));
                out.len() - 1
            });
            let unit = match kind {
                "Temperature" => Unit::Celsius,
                "Voltage" => Unit::Volt,
                "Fan" => Unit::Rpm,
                "Clock" => Unit::Mhz,
                "Power" => Unit::Watt,
                "Load" | "Level" | "Control" => Unit::Percent,
                "Throughput" => Unit::BytesPerSec,
                _ => Unit::Plain,
            };
            let mut reading = num(format!("{name} {}", kind.to_lowercase()), v, unit);
            if unit == Unit::Celsius {
                reading.heat = Some(heat_of(name, device));
            }
            if !out[i].readings.iter().any(|x| x.name == reading.name) {
                out[i].push(reading);
            }
        }
        out
    }
}

/// Joins groups of the same key, in the order they first come.
fn merge(groups: Vec<Group>) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for g in groups {
        match out.iter_mut().find(|o| o.key == g.key) {
            Some(o) => {
                if o.title.is_empty() {
                    o.title = g.title;
                }
                for r in g.readings {
                    if !o.readings.iter().any(|x| x.name == r.name) {
                        o.readings.push(r);
                    }
                }
            }
            None => out.push(g),
        }
    }
    out
}

fn cache_size(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{} MB", bytes >> 20)
    } else {
        format!("{} KB", bytes >> 10)
    }
}

/// "8 x 48 KB (12-way)".
pub fn cache_text(c: &cpu::Cache) -> String {
    let ways = if c.ways == 255 {
        "fully associative".to_string()
    } else {
        format!("{}-way", c.ways)
    };
    if c.count > 1 {
        format!("{} x {} ({ways})", c.count, cache_size(c.size as u64))
    } else {
        format!("{} ({ways})", cache_size(c.size as u64))
    }
}

/// "16 GB DDR5-6000 Kingston KF564C32-16, 1.10 V".
fn module_text(m: &smbios::Module) -> String {
    let mut t = format!("{} GB {}", m.size >> 30, m.kind);
    if let Some(s) = m.configured.or(m.speed) {
        t.push_str(&format!("-{s}"));
    }
    for p in [&m.maker, &m.part] {
        if !p.is_empty() {
            t.push(' ');
            t.push_str(p);
        }
    }
    if let Some(v) = m.volts {
        t.push_str(&format!(", {v:.2} V"));
    }
    if let Some(r) = m.ranks {
        t.push_str(&format!(", {r} rank{}", if r == 1 { "" } else { "s" }));
    }
    if m.ecc {
        t.push_str(", ECC");
    }
    t
}

fn fixed(what: u32) -> Vec<Group> {
    let bios = smbios::read().unwrap_or_default();
    let hypervisor = cpu::hypervisor();
    let mut out = Vec::new();
    if what & scope::CPU != 0 {
        let t = cpu::topology();
        let mut g = Group::new("cpu", "", '\u{E950}', 0);
        if let Some(mhz) = crow_win32::sysinfo::cpu().mhz {
            g.push(text("Base clock", Unit::Mhz.format(mhz as f64)));
        }
        if !bios.socket.is_empty() {
            g.push(text("Socket", bios.socket.clone()));
        }
        g.push(text(
            "Cores and logical processors",
            format!("{} and {}", t.cores, t.logical.len()),
        ));
        g.push(text(
            "Sockets and NUMA nodes",
            format!("{} and {}", t.packages, t.numa_nodes),
        ));
        for c in &t.caches {
            let kind = match c.kind {
                cpu::CacheKind::Instruction => "instruction cache",
                cpu::CacheKind::Data => "data cache",
                _ => "cache",
            };
            g.push(text(format!("L{} {kind}", c.level), cache_text(c)));
        }
        let f = firmware::read();
        g.push(text(
            "Virtualization",
            match &hypervisor {
                Some(h) => format!("on, in use by {h}"),
                None => if f.virtualization { "on" } else { "off" }.into(),
            },
        ));
        if let Some(m) = cpu::microcode() {
            g.push(text("Microcode", m));
        }
        if let Some(i) = cpu::identifier() {
            g.push(text("Identifier", i));
        }
        g.push(text("Instruction sets", cpu::instruction_sets().join(", ")));
        out.push(g);
    }
    if what & scope::MEMORY != 0 {
        let mut g = Group::new("memory", "", '\u{E964}', 10);
        let filled: Vec<&smbios::Module> = bios.modules.iter().filter(|m| m.size > 0).collect();
        for m in &filled {
            let mut slot = m.slot.clone();
            if !m.bank.is_empty() {
                slot = format!("{slot}, {}", m.bank);
            }
            g.push(text(slot, module_text(m)));
        }
        if bios.slots > 0 {
            g.push(text(
                "Slots used",
                format!("{} of {}", filled.len(), bios.slots),
            ));
        }
        if let Some(m) = bios.max_memory {
            g.push(text("Board takes up to", format!("{} GB", m >> 30)));
        }
        g.push(missing(
            "Timings (CL, tRCD, tRP)",
            "only the memory controller knows them, and reading it needs a kernel driver",
        ));
        out.push(g);
    }
    if what & scope::SYSTEM != 0 {
        let f = firmware::read();
        let on = |b: bool| if b { "on" } else { "off" };
        let mut g = Group::new("system", "Board and firmware", '\u{E977}', 70);
        let board = format!("{} {} {}", bios.board_maker, bios.board, bios.board_version);
        if !bios.board.is_empty() {
            g.push(text("Board", board.trim().to_string()));
        }
        if !bios.bios_version.is_empty() {
            g.push(text(
                "Firmware",
                format!(
                    "{} {} ({})",
                    bios.bios_vendor, bios.bios_version, bios.bios_date
                ),
            ));
        }
        g.push(text(
            "Starts with",
            match f.uefi {
                Some(true) => "UEFI",
                Some(false) => "BIOS (legacy)",
                None => "unknown",
            },
        ));
        g.push(match f.secure_boot {
            Some(s) => text("Secure Boot", on(s)),
            None => missing("Secure Boot", "not offered by this firmware"),
        });
        g.push(match f.tpm {
            Some(v) => text("TPM", v),
            None => text("TPM", "none found"),
        });
        if let Ok(w) = wmi::Wmi::connect(r"root\Microsoft\Windows\DeviceGuard")
            && let Ok(r) = w.query(
                "SELECT VirtualizationBasedSecurityStatus FROM Win32_DeviceGuard",
                &["VirtualizationBasedSecurityStatus"],
            )
            && let Some(v) = r.first().and_then(|r| r[0].number())
        {
            g.push(text(
                "Virtualization-based security",
                match v as u32 {
                    0 => "off",
                    1 => "on, but not running",
                    _ => "running",
                },
            ));
        }
        for (name, used) in &bios.expansion {
            g.push(text(
                format!("Slot {name}"),
                if *used { "in use" } else { "empty" },
            ));
        }
        out.push(g);
    }
    out
}

fn addresses() -> Vec<Group> {
    adapters::list()
        .into_iter()
        .filter(|a| a.up && !a.mac.is_empty())
        .map(|a| {
            let mut g = Group::new(format!("net:{}", a.name), "", '\u{E839}', 60);
            let join = |v: Vec<String>| v.join(", ");
            for (name, v) in [
                (
                    "IPv4 address",
                    join(a.ipv4.iter().map(|i| i.to_string()).collect()),
                ),
                (
                    "IPv6 address",
                    join(a.ipv6.iter().map(|i| i.to_string()).collect()),
                ),
                (
                    "Router",
                    join(a.gateways.iter().map(|i| i.to_string()).collect()),
                ),
                (
                    "DNS servers",
                    join(a.dns.iter().map(|i| i.to_string()).collect()),
                ),
            ] {
                if !v.is_empty() {
                    g.push(text(name, v));
                }
            }
            g.push(text("Largest packet (MTU)", format!("{} bytes", a.mtu)));
            g
        })
        // Only adapters the counters also show: virtual ones have no readings to go with.
        .filter({
            let real: Vec<String> = net::interfaces().into_iter().map(|i| i.alias).collect();
            move |g| real.iter().any(|a| g.key == format!("net:{a}"))
        })
        .collect()
}

fn gateways() -> Vec<(String, Ipv4Addr)> {
    let real: Vec<String> = net::interfaces().into_iter().map(|i| i.alias).collect();
    adapters::list()
        .into_iter()
        .filter(|a| a.up && real.contains(&a.name))
        .filter_map(|a| {
            a.gateways.iter().find_map(|g| match g {
                IpAddr::V4(v) => Some((a.name.clone(), *v)),
                IpAddr::V6(_) => None,
            })
        })
        .collect()
}

/// The ATA attributes whose raw value is a plain count everywhere.
const ATA_COUNTS: [(u8, &str, Unit); 13] = [
    (9, "Power-on time", Unit::Hours),
    (12, "Power cycles", Unit::Count),
    (4, "Spin-ups", Unit::Count),
    (193, "Head parkings", Unit::Count),
    (192, "Power-loss head parkings", Unit::Count),
    (5, "Reallocated sectors", Unit::Count),
    (196, "Reallocation events", Unit::Count),
    (197, "Sectors waiting for reallocation", Unit::Count),
    (198, "Unreadable sectors", Unit::Count),
    (10, "Spin-up retries", Unit::Count),
    (184, "End-to-end errors", Unit::Count),
    (187, "Uncorrectable errors", Unit::Count),
    (199, "Cable errors (CRC)", Unit::Count),
];

/// Sound, worrying or failing, in words, from ATA attributes.
fn ata_health(a: &[drive::Attribute]) -> String {
    let name = |id: u8| {
        ATA_COUNTS
            .iter()
            .find(|c| c.0 == id)
            .map_or_else(|| format!("attribute {id}"), |c| c.1.to_lowercase())
    };
    if let Some(x) = a.iter().find(|x| x.threshold > 0 && x.value <= x.threshold) {
        return format!("FAILING: {} is past the maker's limit", name(x.id));
    }
    let bad: Vec<String> = a
        .iter()
        .filter(|x| [5, 197, 198, 187].contains(&x.id))
        .map(|x| (name(x.id), x.raw & 0xFFFF_FFFF))
        .filter(|(_, n)| *n > 0)
        .map(|(t, n)| format!("{n} {t}"))
        .collect();
    if bad.is_empty() {
        "good".into()
    } else {
        format!("take care: {}", bad.join(", "))
    }
}

/// The SMART report of a disk, as old as [`ATA_EVERY`] at most.
fn ata_report(known: &mut HashMap<u32, (Instant, Smart)>, n: u32) -> Smart {
    match known.get(&n) {
        Some((t, s)) if t.elapsed() < ATA_EVERY && *s != Smart::Asleep => s.clone(),
        _ => {
            let s = drive::smart(n);
            known.insert(n, (Instant::now(), s.clone()));
            s
        }
    }
}

fn drives(ata: &mut HashMap<u32, (Instant, Smart)>) -> Vec<Group> {
    let mut out = Vec::new();
    for d in drive::list() {
        let n = d.number;
        let mut g = Group::new(format!("drive:{n:02}"), "", '\u{EDA2}', 30 + n);
        let disk = d.spinning == Some(true);
        let temps = if !disk || drive::awake(n) {
            drive::temperatures(n)
        } else {
            None
        };
        match &temps {
            Some(t) => {
                let hot = t
                    .warning
                    .map_or(if disk { 55.0 } else { 75.0 }, |w| w as f32);
                let warm = if disk { 45.0 } else { (hot - 15.0).max(50.0) };
                for (i, c) in t.sensors.iter().enumerate() {
                    // The first sensor is often the composite again.
                    if i == 1 && t.sensors.len() > 1 && t.sensors[0] == *c && t.sensors.len() == 2 {
                        continue;
                    }
                    let name = match i {
                        0 => "Temperature".to_string(),
                        _ => format!("Temperature, sensor {i}"),
                    };
                    g.push(temp(name, *c as f64, warm, hot));
                }
            }
            None if drive::awake(n) => g.push(missing(
                "Temperature",
                "the drive doesn't report it to Windows",
            )),
            None => g.push(missing("Temperature", "asleep: left so")),
        }
        match d.bus {
            Bus::Nvme => match drive::nvme_health(n) {
                Some(h) => {
                    g.push(text(
                        "Health",
                        if h.warnings.is_empty() {
                            format!(
                                "good, {}% of its life left",
                                100u8.saturating_sub(h.used_pct)
                            )
                        } else {
                            format!("TAKE CARE: {}", h.warnings.join(", "))
                        },
                    ));
                    let tb = |b: u128| b as f64 / 1e12;
                    for (name, v, u) in [
                        ("Life used", h.used_pct as f64, Unit::Percent),
                        ("Spare blocks", h.spare_pct as f64, Unit::Percent),
                        ("Written in all", tb(h.written_bytes), Unit::Terabytes),
                        ("Read in all", tb(h.read_bytes), Unit::Terabytes),
                        ("Power-on time", h.power_on_hours as f64, Unit::Hours),
                        ("Power cycles", h.power_cycles as f64, Unit::Count),
                        ("Unsafe shutdowns", h.unsafe_shutdowns as f64, Unit::Count),
                        ("Media errors", h.media_errors as f64, Unit::Count),
                        ("Error log entries", h.error_log_entries as f64, Unit::Count),
                        (
                            "Minutes too warm",
                            h.warning_minutes as f64 + h.critical_minutes as f64,
                            Unit::Count,
                        ),
                    ] {
                        g.push(num(name, v, u));
                    }
                }
                None => g.push(missing("Health", "the drive doesn't give its health log")),
            },
            Bus::Sata => match ata_report(ata, n) {
                Smart::Read(a) => {
                    g.push(text("Health", ata_health(&a)));
                    for (id, name, unit) in ATA_COUNTS {
                        if let Some(x) = a.iter().find(|x| x.id == id) {
                            g.push(num(name, (x.raw & 0xFFFF_FFFF) as f64, unit));
                        }
                    }
                    // Written and read, in sectors of 512 bytes on the drives that count so.
                    for (id, name) in [(241, "Written in all"), (242, "Read in all")] {
                        if let Some(x) = a.iter().find(|x| x.id == id) {
                            g.push(num(name, x.raw as f64 * 512.0 / 1e12, Unit::Terabytes));
                        }
                    }
                }
                Smart::Asleep => g.push(missing("Health", "asleep: left so")),
                Smart::Unavailable(why) => g.push(missing("Health", why)),
            },
            Bus::Usb => g.push(missing(
                "Health",
                "USB bridges don't pass health reports on in a documented way",
            )),
            _ => {}
        }
        g.push(text(
            "Drive",
            format!(
                "{:.2} TB {}, {}",
                d.size as f64 / 1e12,
                if disk { "hard disk" } else { "SSD" },
                d.bus.label(),
            ),
        ));
        if !d.firmware.is_empty() {
            g.push(text("Firmware", d.firmware.clone()));
        }
        out.push(g);
    }
    out
}

fn displays() -> Vec<Group> {
    let list = monitor::list();
    let modes = crow_win32::sysinfo::displays();
    let mut out = Vec::new();
    for (i, d) in list.iter().enumerate() {
        let e = d.edid.clone().unwrap_or_default();
        let name = if e.name.is_empty() {
            "Display".to_string()
        } else if e.maker.is_empty() {
            e.name.clone()
        } else {
            format!("{} {}", e.maker, e.name)
        };
        let mut g = Group::new(
            format!("display:{i}"),
            format!("{name}{}", if d.primary { " (main display)" } else { "" }),
            '\u{E7F4}',
            72,
        );
        let mode = modes
            .iter()
            .find(|m| (m.name == e.name) || (m.width, m.height) == (d.width, d.height));
        g.push(text(
            "Picture",
            match mode {
                Some(m) => format!(
                    "{} x {}, {:.0} Hz, {} bits per color, {}",
                    d.width, d.height, m.hz, d.bits, m.connection
                ),
                None => format!("{} x {}, {} bits per color", d.width, d.height, d.bits),
            },
        ));
        g.push(text(
            "HDR",
            match (d.hdr_on, e.hdr10) {
                (true, _) => "on",
                (false, true) => "off (the display takes HDR10)",
                (false, false) => "not offered",
            },
        ));
        if let Some((lo, hi)) = e.range_hz {
            g.push(text(
                "Refresh rates",
                format!(
                    "{lo} to {hi} Hz{}",
                    if e.continuous {
                        ", anything between (variable refresh)"
                    } else {
                        ""
                    }
                ),
            ));
        }
        if d.primaries[0][0] > 0.0 {
            g.push(text(
                "Color gamut",
                format!("{:.0}% of sRGB", monitor::gamut_of_srgb(&d.primaries)),
            ));
        }
        if d.max_nits > 0.0 {
            g.push(text(
                "Brightness it reports",
                format!(
                    "{:.0} nits ({:.0} full screen)",
                    d.max_nits, d.full_frame_nits
                ),
            ));
        }
        if let Some((w, h)) = e.size_cm {
            let inch = ((w * w + h * h) as f64).sqrt() / 2.54;
            let ppi = ((d.width * d.width + d.height * d.height) as f64).sqrt() / inch;
            g.push(text(
                "Size",
                format!("{inch:.1} inches ({w} x {h} cm), {ppi:.0} pixels per inch"),
            ));
        }
        if e.year > 1990 {
            g.push(text("Made in", e.year.to_string()));
        }
        out.push(g);
    }
    out
}

fn audio() -> Option<Group> {
    let list = sound::devices().ok()?;
    let mut g = Group::new("audio", "Sound devices", '\u{E767}', 74);
    for d in list {
        let mut t = if d.output { "output" } else { "input" }.to_string();
        if let Some((rate, bits, ch)) = sound::format(&d.id) {
            t.push_str(&format!(
                ", {:.1} kHz, {bits} bits, {ch} channel{}",
                rate as f32 / 1000.0,
                if ch == 1 { "" } else { "s" }
            ));
        }
        if let Some((level, muted)) = d.volume {
            t.push_str(&if muted {
                ", muted".to_string()
            } else {
                format!(", volume {:.0}%", level * 100.0)
            });
        }
        if d.default {
            t.push_str(" (default)");
        }
        let mut name = d.name.clone();
        let mut k = 2;
        while g.readings.iter().any(|r| r.name == name) {
            name = format!("{} ({k})", d.name);
            k += 1;
        }
        g.push(text(name, t));
    }
    (!g.readings.is_empty()).then_some(g)
}

fn usb_devices() -> Option<Group> {
    let mut g = Group::new("usb", "USB devices", '\u{E88E}', 76);
    for d in usb::list().into_iter().filter(|d| !d.hub) {
        let mut t = format!("{} ({:04X}:{:04X})", d.speed, d.vendor, d.product);
        if d.could_be_faster {
            t.push_str(", would run faster in a USB 3 port");
        }
        let mut name = d.name.clone();
        let mut k = 2;
        while g.readings.iter().any(|r| r.name == name) {
            name = format!("{} ({k})", d.name);
            k += 1;
        }
        g.push(text(name, t));
    }
    (!g.readings.is_empty()).then_some(g)
}

fn battery() -> Option<Group> {
    let s = power::status();
    if !s.has_battery {
        return None;
    }
    let mut g = Group::new("battery", "Battery", '\u{E83F}', 71);
    g.push(match s.battery {
        Some(p) => num("Charge", p as f64, Unit::Percent),
        None => missing("Charge", "Windows doesn't know it"),
    });
    g.push(text(
        "State",
        match (s.charging, s.on_ac) {
            (true, _) => "charging",
            (false, Some(true)) => "plugged in",
            (false, Some(false)) => "on battery",
            (false, None) => "unknown",
        },
    ));
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disks_are_judged_by_their_counts_and_limits() {
        let a = |id, value, threshold, raw| drive::Attribute {
            id,
            value,
            worst: value,
            threshold,
            raw,
        };
        assert_eq!(ata_health(&[a(5, 100, 10, 0), a(9, 80, 0, 4000)]), "good");
        assert!(ata_health(&[a(197, 100, 0, 8)]).starts_with("take care: 8 sectors waiting"));
        assert!(ata_health(&[a(5, 9, 10, 500)]).starts_with("FAILING"));
    }

    #[test]
    fn reads_this_pc() {
        let _com = crow_win32::com::init_mta().unwrap();
        let mut s = Slow::open(scope::ALL);
        for what in ["first", "next"] {
            let t = Instant::now();
            let g = s.read();
            eprintln!(
                "{what} slow reading: {:.1} ms",
                t.elapsed().as_secs_f64() * 1000.0
            );
            assert!(g.iter().any(|g| g.key == "cpu"));
        }
    }

    #[test]
    fn groups_of_one_device_join() {
        let g = |t: &str, n: &str| {
            let mut g = Group::new("net:Ethernet", t, 'x', 1);
            g.push(text(n, "1"));
            g
        };
        let m = merge(vec![g("", "a"), g("Ethernet", "b"), g("", "a")]);
        assert_eq!((m.len(), m[0].title.as_str()), (1, "Ethernet"));
        assert_eq!(m[0].readings.len(), 2);
    }

    #[test]
    fn caches_and_modules_read_well() {
        let c = cpu::Cache {
            level: 2,
            kind: cpu::CacheKind::Unified,
            size: 1 << 20,
            line: 64,
            ways: 16,
            count: 8,
        };
        assert_eq!(cache_text(&c), "8 x 1 MB (16-way)");
        let m = smbios::Module {
            size: 16 << 30,
            kind: "DDR5",
            configured: Some(6000),
            maker: "Kingston".into(),
            volts: Some(1.1),
            ..Default::default()
        };
        assert_eq!(module_text(&m), "16 GB DDR5-6000 Kingston, 1.10 V");
    }
}
