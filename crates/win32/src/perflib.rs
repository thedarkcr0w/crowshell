//! Performance counters straight from their providers ("PerfLib V2 consumer functions"), for a
//! process that stays: PDH (`perf`) keeps the names of every counter on the PC in memory (4 MB)
//! and needs 160 ms to load them before the first reading. Counter sets are found by their
//! English names here too.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/perfctrs/using-the-perflib-functions-to-consume-counter-data>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/perflib/nf-perflib-perfquerycounterdata>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/perflib/nf-perflib-perfquerycountersetregistrationinfo>
//! - the counter types' formulas:
//!   <https://learn.microsoft.com/en-us/windows/win32/wmisdk/countertype-qualifier>

use std::collections::HashMap;
use std::time::Instant;

use windows::Win32::Foundation::{ERROR_NOT_ENOUGH_MEMORY, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfEntry2, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows::Win32::System::Performance::{
    PERF_COUNTER_HEADER, PERF_COUNTER_IDENTIFIER, PERF_COUNTER_REG_INFO, PERF_COUNTERSET_REG_INFO,
    PERF_DATA_HEADER, PERF_INSTANCE_HEADER, PERF_MULTI_INSTANCES, PERF_MULTIPLE_INSTANCES,
    PERF_REG_COUNTER_ENGLISH_NAMES, PERF_REG_COUNTERSET_ENGLISH_NAME, PERF_REG_COUNTERSET_STRUCT,
    PERF_STRING_BUFFER_HEADER, PERF_STRING_COUNTER_HEADER, PERF_WILDCARD_INSTANCE, PerfAddCounters,
    PerfCloseQueryHandle, PerfEnumerateCounterSet, PerfOpenQueryHandle, PerfQueryCounterData,
    PerfQueryCounterSetRegistrationInfo, PerfRegInfoType,
};
use windows::core::{GUID, PCWSTR};

use crate::perf::{Counters, Sample, hottest_zone};

const SUCCESS: u32 = 0;
// Counter types (`winperf.h`).
const RAW_COUNT: u32 = 0x0001_0000;
const LARGE_RAW_COUNT: u32 = 0x0001_0100;
/// 100 ns spent busy.
const BUSY_TIMER: u32 = 0x2051_0500;
/// 100 ns spent idle.
const IDLE_TIMER: u32 = 0x2151_0500;
/// A sum, to be divided by its base counter's.
const AVERAGE: u32 = 0x4002_0500;
const AVERAGE_BASE: u32 = 0x4003_0402;

/// Reads a structure at `at`, if all of it is inside `b`.
fn get<T: Copy>(b: &[u8], at: usize) -> Option<T> {
    let end = at.checked_add(size_of::<T>())?;
    // SAFETY: the bytes are inside `b`; `T` is one of the plain C structures or integers above
    // (any bytes are a valid value), read unaligned.
    (end <= b.len()).then(|| unsafe { b.as_ptr().add(at).cast::<T>().read_unaligned() })
}

/// The NUL-terminated UTF-16 at `at`.
fn text(b: &[u8], at: usize) -> Option<String> {
    let units: Vec<u16> = b
        .get(at..)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|u| *u != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn registered(set: &GUID, what: PerfRegInfoType) -> Option<Vec<u8>> {
    let mut n = 0u32;
    // SAFETY: this computer; a size query without a buffer.
    unsafe { PerfQueryCounterSetRegistrationInfo(PCWSTR::null(), set, what, 0, None, &mut n) };
    let mut b = vec![0u8; n as usize];
    // SAFETY: as above, with a buffer of the size asked for.
    let r = unsafe {
        PerfQueryCounterSetRegistrationInfo(PCWSTR::null(), set, what, 0, Some(&mut b), &mut n)
    };
    b.truncate(n as usize);
    (r == SUCCESS && !b.is_empty()).then_some(b)
}

/// The counter sets on this PC with these English names.
fn find_sets<const N: usize>(names: [&str; N]) -> [Option<GUID>; N] {
    let mut found = [None; N];
    let mut n = 0u32;
    // SAFETY: this computer; a size query without a buffer.
    unsafe { PerfEnumerateCounterSet(PCWSTR::null(), None, &mut n) };
    let mut sets = vec![GUID::zeroed(); n as usize];
    // SAFETY: as above, with room for that many.
    if unsafe { PerfEnumerateCounterSet(PCWSTR::null(), Some(&mut sets), &mut n) } != SUCCESS {
        return found;
    }
    for set in &sets {
        let name = registered(set, PERF_REG_COUNTERSET_ENGLISH_NAME).and_then(|b| text(&b, 0));
        if let Some(i) = names.iter().position(|n| Some(*n) == name.as_deref()) {
            found[i] = Some(*set);
            if found.iter().all(Option::is_some) {
                break;
            }
        }
    }
    found
}

/// One counter of every instance of a set. Closed on drop.
struct Query {
    handle: HANDLE,
    kind: u32,
    /// How much room the last answer took, in `u64`s.
    room: usize,
}

impl Query {
    /// `name` is the counter's English name.
    fn open(set: &GUID, name: &str) -> Option<Self> {
        let c = Self::about(set, name)?;
        matches!(
            c.Type,
            RAW_COUNT | LARGE_RAW_COUNT | BUSY_TIMER | IDLE_TIMER
        )
        .then(|| Self::any(set, c.CounterId, c.Type))?
    }

    fn about(set: &GUID, name: &str) -> Option<PERF_COUNTER_REG_INFO> {
        let names = registered(set, PERF_REG_COUNTER_ENGLISH_NAMES)?;
        let header: PERF_STRING_BUFFER_HEADER = get(&names, 0)?;
        let id = (0..header.dwCounters as usize).find_map(|i| {
            let at = size_of::<PERF_STRING_BUFFER_HEADER>()
                + i * size_of::<PERF_STRING_COUNTER_HEADER>();
            let s: PERF_STRING_COUNTER_HEADER = get(&names, at)?;
            (text(&names, s.dwOffset as usize)? == name).then_some(s.dwCounterId)
        })?;
        let about = registered(set, PERF_REG_COUNTERSET_STRUCT)?;
        let header: PERF_COUNTERSET_REG_INFO = get(&about, 0)?;
        (0..header.NumCounters as usize).find_map(|i| {
            let at = size_of::<PERF_COUNTERSET_REG_INFO>() + i * size_of::<PERF_COUNTER_REG_INFO>();
            get(&about, at).filter(|c: &PERF_COUNTER_REG_INFO| c.CounterId == id)
        })
    }

    /// Counter `id`, whatever kind it is.
    fn any(set: &GUID, id: u32, kind: u32) -> Option<Self> {
        let mut handle = HANDLE::default();
        // SAFETY: this computer; `handle` outlives the call and is closed in Drop.
        if unsafe { PerfOpenQueryHandle(PCWSTR::null(), &mut handle) } != SUCCESS {
            return None;
        }
        let query = Self {
            handle,
            kind,
            room: 0,
        };
        /// The identifier with its instance name behind it, padded to 8 bytes.
        #[repr(C, align(8))]
        struct Wanted {
            id: PERF_COUNTER_IDENTIFIER,
            instance: [u16; 4],
        }
        // SAFETY: a static NUL-terminated string ("*").
        let star = unsafe { *PERF_WILDCARD_INSTANCE.0 };
        let mut wanted = Wanted {
            id: PERF_COUNTER_IDENTIFIER {
                CounterSetGuid: *set,
                Size: size_of::<Wanted>() as u32,
                CounterId: id,
                InstanceId: u32::MAX,
                ..Default::default()
            },
            instance: [star, 0, 0, 0],
        };
        let size = wanted.id.Size;
        // SAFETY: a live query; one identifier of the size given, followed by its instance
        // name; it outlives the call, which writes its status.
        let r = unsafe { PerfAddCounters(query.handle, (&raw mut wanted).cast(), size) };
        (r == SUCCESS && wanted.id.Status == SUCCESS).then_some(query)
    }

    /// Reads the counter: `each` gets every instance's name (UTF-16 bytes) and value. Returns
    /// when, in 100 ns units.
    fn read(&mut self, mut each: impl FnMut(&[u8], u64)) -> Option<i64> {
        let mut n = 0u32;
        // Only for the moment: that of the graphics card is over 100 KB (`u64` aligns what is
        // in it).
        let mut buffer = vec![0u64; self.room];
        for _ in 0..3 {
            let room = (buffer.len() * 8) as u32;
            let at = (room > 0).then(|| buffer.as_mut_ptr().cast());
            // SAFETY: a live query; the buffer has `room` bytes, aligned for the header.
            match unsafe { PerfQueryCounterData(self.handle, at, room, &mut n) } {
                SUCCESS => break,
                // Instances come and go: leave room for some more.
                e if e == ERROR_NOT_ENOUGH_MEMORY.0 => {
                    buffer.resize(n as usize / 8 + 512, 0);
                    self.room = buffer.len();
                    n = 0;
                }
                _ => return None,
            }
        }
        // SAFETY: the buffer's own memory, all of it initialized.
        let b = unsafe {
            core::slice::from_raw_parts(
                buffer.as_ptr().cast::<u8>(),
                (n as usize).min(buffer.len() * 8),
            )
        };
        let header: PERF_DATA_HEADER = get(b, 0)?;
        let mut at = size_of::<PERF_DATA_HEADER>();
        let counter: PERF_COUNTER_HEADER = get(b, at)?;
        at += size_of::<PERF_COUNTER_HEADER>();
        if counter.dwStatus != SUCCESS || counter.dwType != PERF_MULTIPLE_INSTANCES {
            // No instances (no such hardware) are not an error.
            return Some(header.PerfTime100NSec);
        }
        let all: PERF_MULTI_INSTANCES = get(b, at)?;
        at += size_of::<PERF_MULTI_INSTANCES>();
        for _ in 0..all.dwInstances {
            let i: PERF_INSTANCE_HEADER = get(b, at)?;
            let name = b.get(at + size_of::<PERF_INSTANCE_HEADER>()..at + i.Size as usize)?;
            // The name ends at its NUL; padding follows.
            let len = name.as_chunks::<2>().0.iter().position(|c| *c == [0, 0]);
            let name = &name[..len.unwrap_or(name.len() / 2) * 2];
            at += i.Size as usize;
            // `PERF_COUNTER_DATA`: the value's size, and that of all of this.
            let (bytes, size): (u32, u32) = (get(b, at)?, get(b, at + 4)?);
            let value = match bytes {
                8 => get::<u64>(b, at + 8)?,
                4 => u64::from(get::<u32>(b, at + 8)?),
                _ => return None,
            };
            each(name, value);
            at += (size as usize).max(8);
        }
        Some(header.PerfTime100NSec)
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: the handle opened in `open`, closed once.
        unsafe { PerfCloseQueryHandle(self.handle) };
    }
}

/// The share of time something was busy, per instance, from a timer counter.
struct Busy {
    query: Query,
    last: HashMap<Box<[u8]>, u64>,
    at: Option<i64>,
}

impl Busy {
    fn open(set: &GUID, name: &str) -> Option<Self> {
        let query = Query::open(set, name)?;
        matches!(query.kind, BUSY_TIMER | IDLE_TIMER).then(|| Self {
            query,
            last: HashMap::new(),
            at: None,
        })
    }

    /// Percent busy since the last reading, for the instances `wanted` picks by name.
    fn read(&mut self, wanted: impl Fn(&[u8]) -> bool, mut each: impl FnMut(&[u8], f64)) -> bool {
        let mut now = Vec::with_capacity(self.last.len() + 8);
        let at = self.query.read(|name, v| {
            if wanted(name) {
                now.push((Box::<[u8]>::from(name), v));
            }
        });
        let Some(at) = at else { return false };
        let passed = self.at.map_or(0, |last| at - last) as f64;
        if passed > 0.0 {
            for (name, v) in &now {
                if let Some(d) = self.last.get(name).and_then(|last| v.checked_sub(*last)) {
                    let share = d as f64 / passed * 100.0;
                    each(
                        name,
                        match self.query.kind {
                            IDLE_TIMER => 100.0 - share,
                            _ => share,
                        }
                        .max(0.0),
                    );
                }
            }
        }
        self.last = now.into_iter().collect();
        self.at = Some(at);
        true
    }
}

fn utf16_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// "group,number" of a logical processor; not the totals.
fn processor(name: &[u8]) -> Option<(u32, u32)> {
    let s = text(name, 0)?;
    let (group, number) = s.split_once(',')?;
    Some((group.parse().ok()?, number.parse().ok()?))
}

/// How much the PC's network adapters receive and send.
#[derive(Default)]
struct Network {
    /// The adapters that are up: LUID, and bytes received and sent so far.
    adapters: Vec<(u64, u64, u64)>,
    at: Option<Instant>,
    /// Readings until they are looked for again.
    look_in: u32,
}

impl Network {
    /// Adapters are looked for at every this many readings (a minute), and when the network
    /// changed ([`PcLoad::network_changed`]): that takes 1 ms, for the fifty there are with
    /// every filter and miniport; asking one of them takes 0.03.
    const LOOK: u32 = 30;

    /// Bytes per second since the last reading, received and sent.
    fn read(&mut self) -> (f64, f64) {
        let mut now = Vec::with_capacity(self.adapters.len());
        let due = self.look_in == 0;
        self.look_in = if due { Self::LOOK } else { self.look_in } - 1;
        if !(due && Self::look(&mut now)) {
            now.extend(self.adapters.iter().filter_map(|a| Self::ask(a.0)));
            if now.len() < self.adapters.len() {
                self.look_in = 0; // one is gone
            }
        }
        let at = Instant::now();
        let seconds = self
            .at
            .map_or(0.0, |last| at.duration_since(last).as_secs_f64());
        let (mut down, mut up) = (0, 0);
        for (luid, d, u) in &now {
            if let Some(last) = self.adapters.iter().find(|a| a.0 == *luid) {
                down += d.saturating_sub(last.1);
                up += u.saturating_sub(last.2);
            }
        }
        self.adapters = now;
        self.at = Some(at);
        if seconds > 0.0 {
            (down as f64 / seconds, up as f64 / seconds)
        } else {
            (0.0, 0.0)
        }
    }

    /// <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-getiftable2>
    fn look(adapters: &mut Vec<(u64, u64, u64)>) -> bool {
        let mut table: *mut MIB_IF_TABLE2 = core::ptr::null_mut();
        // SAFETY: `table` outlives the call, which allocates the table; it is freed below.
        let r = unsafe { GetIfTable2(&mut table) };
        if r.ok().is_err() || table.is_null() {
            return false;
        }
        // SAFETY: the table has `NumEntries` rows, and lives until it is freed here, once.
        unsafe {
            let rows =
                core::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
            // `HardwareInterface` (bit 0) and not `FilterInterface` (bit 1), and up.
            adapters.extend(
                rows.iter()
                    .filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01)
                    .filter(|r| r.OperStatus == IfOperStatusUp)
                    .map(|r| (r.InterfaceLuid.Value, r.InOctets, r.OutOctets)),
            );
            FreeMibTable(table.cast());
        }
        true
    }

    /// <https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-getifentry2>
    fn ask(luid: u64) -> Option<(u64, u64, u64)> {
        let mut row = MIB_IF_ROW2 {
            InterfaceLuid: NET_LUID_LH { Value: luid },
            ..Default::default()
        };
        // SAFETY: the row names the adapter by its LUID and outlives the call.
        unsafe { GetIfEntry2(&mut row) }.ok().ok()?;
        Some((luid, row.InOctets, row.OutOctets))
    }
}

/// How fast the network is, for who wants to know nothing else.
#[derive(Default)]
pub struct NetLoad(Network);

impl NetLoad {
    /// Bytes per second since the last reading, received and sent.
    pub fn sample(&mut self) -> (f64, f64) {
        self.0.read()
    }

    /// As [`PcLoad::network_changed`].
    pub fn network_changed(&mut self) {
        self.0.look_in = 0;
    }
}

/// What the dock's PC card and the system monitor show.
pub struct PcLoad(Source);

enum Source {
    Light(Box<Light>),
    /// Where something of `Light` is missing.
    Pdh(Counters),
}

struct Light {
    /// Video memory in use, once it was asked for.
    vram: Option<Option<Query>>,
    cores: Busy,
    gpu: Option<Busy>,
    zone_tenths: Option<Query>,
    zone_kelvin: Option<Query>,
    network: Network,
}

impl PcLoad {
    /// Opens the counters and takes the first reading, which the rates start from.
    pub fn open() -> crate::Result<Self> {
        match Light::open() {
            Some(l) => Ok(Self(Source::Light(Box::new(l)))),
            None => Counters::open().map(|c| Self(Source::Pdh(c))),
        }
    }

    /// Reads them: of a [`Sample`], the cores, the network, the GPU and the thermal zones.
    pub fn sample(&mut self) -> Sample {
        match &mut self.0 {
            Source::Light(l) => l.sample(),
            Source::Pdh(c) => c.sample(),
        }
    }

    /// The network changed: there may be other adapters.
    pub fn network_changed(&mut self) {
        if let Source::Light(l) = &mut self.0 {
            l.network.look_in = 0;
        }
    }

    /// Dedicated video memory in use on the busiest adapter, bytes.
    pub fn vram(&mut self) -> Option<u64> {
        match &mut self.0 {
            Source::Light(l) => l.vram(),
            Source::Pdh(c) => c.sample().vram_used,
        }
    }
}

impl Light {
    fn open() -> Option<Self> {
        let [cpu, gpu, zones] = find_sets([
            "Processor Information",
            "GPU Engine",
            "Thermal Zone Information",
        ]);
        let mut l = Self {
            vram: None,
            cores: Busy::open(&cpu?, "% Processor Time")?,
            gpu: match &gpu {
                // A set without the counter as it is known: PDH may know better.
                Some(set) => Some(Busy::open(set, "Utilization Percentage")?),
                None => None,
            },
            zone_tenths: zones
                .as_ref()
                .and_then(|z| Query::open(z, "High Precision Temperature")),
            zone_kelvin: zones.as_ref().and_then(|z| Query::open(z, "Temperature")),
            network: Network::default(),
        };
        l.sample();
        l.cores.at.is_some().then_some(l)
    }

    fn vram(&mut self) -> Option<u64> {
        let query = self.vram.get_or_insert_with(|| {
            let [set] = find_sets(["GPU Adapter Memory"]);
            Query::open(&set?, "Dedicated Usage")
        });
        let mut most = None;
        query
            .as_mut()?
            .read(|_, used| most = most.max(Some(used)))?;
        most
    }

    fn sample(&mut self) -> Sample {
        let mut cores: Vec<((u32, u32), f64)> = Vec::new();
        self.cores.read(
            |_| true,
            |name, v| cores.extend(processor(name).map(|p| (p, v.min(100.0)))),
        );
        cores.sort_by_key(|(p, _)| *p);

        let engine = utf16_bytes("engtype_3D");
        let gpu = self.gpu.as_mut().and_then(|g| {
            let mut sum = 0.0;
            g.read(|name| name.ends_with(&engine), |_, v| sum += v)
                .then_some(f64::min(sum, 100.0))
        });

        let zone = |q: &mut Option<Query>| {
            let mut v = Vec::new();
            if let Some(q) = q {
                q.read(|name, value| v.push((text(name, 0).unwrap_or_default(), value as f64)));
            }
            v
        };
        let thermal_c = hottest_zone(&zone(&mut self.zone_tenths), &zone(&mut self.zone_kelvin));

        let (net_down, net_up) = self.network.read();
        Sample {
            cores: cores.into_iter().map(|(_, v)| v).collect(),
            net_down,
            net_up,
            network: net_down + net_up,
            thermal_c,
            gpu,
            ..Default::default()
        }
    }
}

/// One counter of every instance of a set, for whoever needs no more than that: amounts as
/// they are, timers as the percentage of the time since the last reading, averages as theirs
/// since then.
pub struct Counter(How);

enum How {
    Amount(Query),
    Busy(Busy),
    Average(Average),
}

/// An average since the last reading: what one counter grew by, for each the other did.
struct Average {
    sum: Query,
    base: Query,
    last: HashMap<Box<[u8]>, (u64, u64)>,
}

impl Average {
    fn open(set: &GUID, name: &str) -> Option<Self> {
        let sum = Query::about(set, name).filter(|c| c.Type == AVERAGE)?;
        Some(Self {
            sum: Query::any(set, sum.CounterId, AVERAGE)?,
            base: Query::any(set, sum.BaseCounterId, AVERAGE_BASE)?,
            last: HashMap::new(),
        })
    }

    fn read(&mut self, wanted: impl Fn(&[u8]) -> bool, mut each: impl FnMut(&[u8], f64)) -> bool {
        let mut now: HashMap<Box<[u8]>, (u64, u64)> = HashMap::new();
        let sums = self.sum.read(|name, v| {
            if wanted(name) {
                now.insert(name.into(), (v, 0));
            }
        });
        let bases = self.base.read(|name, v| {
            if let Some(n) = now.get_mut(name) {
                n.1 = v;
            }
        });
        for (name, (sum, base)) in &now {
            let Some((s, b)) = self.last.get(name) else {
                continue;
            };
            // The base has 32 bits.
            let base = u64::from((*base as u32).wrapping_sub(*b as u32));
            if let (Some(sum), true) = (sum.checked_sub(*s), base > 0) {
                each(name, sum as f64 / base as f64);
            }
        }
        self.last = now;
        sums.and(bases).is_some()
    }
}

impl Counter {
    /// The counters (set and counter, by their English names) this PC has.
    pub fn open<const N: usize>(wanted: [(&str, &str); N]) -> [Option<Self>; N] {
        let sets = find_sets(wanted.map(|w| w.0));
        core::array::from_fn(|i| {
            // A set named twice is found the first time.
            let name = wanted[i].0;
            let set = (0..N).find_map(|k| sets[k].as_ref().filter(|_| wanted[k].0 == name))?;
            let name = wanted[i].1;
            let how = Busy::open(set, name).map(How::Busy);
            let how = how.or_else(|| Average::open(set, name).map(How::Average));
            how.or_else(|| Query::open(set, name).map(How::Amount))
                .map(Self)
        })
    }

    /// Reads it: `each` gets the name and value of every instance whose name ends in one of
    /// `wanted` (in "": all of them).
    pub fn read(&mut self, wanted: &[&str], mut each: impl FnMut(&str, f64)) -> bool {
        let ends: Vec<Vec<u8>> = wanted.iter().map(|w| utf16_bytes(w)).collect();
        let wanted = |n: &[u8]| ends.iter().any(|e| n.ends_with(e));
        let name_of = |b: &[u8]| text(b, 0).unwrap_or_default();
        match &mut self.0 {
            How::Busy(b) => b.read(wanted, |n, v| each(&name_of(n), v)),
            How::Average(a) => a.read(wanted, |n, v| each(&name_of(n), v)),
            How::Amount(q) => q
                .read(|n, v| {
                    if wanted(n) {
                        each(&name_of(n), v as f64);
                    }
                })
                .is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processors_are_told_from_totals() {
        let p = |s: &str| processor(&utf16_bytes(s));
        assert_eq!(p("0,15"), Some((0, 15)));
        assert_eq!(p("1,0"), Some((1, 0)));
        assert_eq!(p("0,_Total"), None);
        assert_eq!(p("_Total"), None);
    }

    #[test]
    fn cut_answers_are_not_read_past_their_end() {
        let b = [1u8, 0, 0, 0, 2, 0];
        assert_eq!(get::<u32>(&b, 0), Some(1));
        assert_eq!(get::<u32>(&b, 3), None);
        assert_eq!(get::<u64>(&b, usize::MAX), None);
        assert_eq!(text(&b, 4).as_deref(), Some("\u{2}"));
        assert_eq!(text(&b, 9), None);
    }

    /// Reads only. Both ways of reading this PC's counters agree.
    #[test]
    fn agrees_with_pdh() {
        let (Some(mut light), Ok(pdh)) = (Light::open(), Counters::open()) else {
            return; // a PC without these counters
        };
        std::thread::sleep(std::time::Duration::from_millis(600));
        let (a, b) = (light.sample(), pdh.sample());
        println!("{a:?}\n{b:?}");
        assert_eq!(a.cores.len(), b.cores.len());
        println!("video memory: {:?} {:?}", light.vram(), b.vram_used);
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        assert!((mean(&a.cores) - mean(&b.cores)).abs() < 50.0);
        assert_eq!(a.gpu.is_some(), b.gpu.is_some());
        assert_eq!(a.thermal_c.is_some(), b.thermal_c.is_some());
    }
}
