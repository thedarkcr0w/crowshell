//! Physical drives: what they are, how warm they are and how worn. Nothing is written to them.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_storage_query_property>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-storage_temperature_data_descriptor>
//! - <https://learn.microsoft.com/en-us/windows/win32/fileio/working-with-nvme-devices> (the
//!   health log page, with the layout the NVM Express specification gives it)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-smart_rcv_drive_data>
//!   (ATA drives; needs administrator rights; attribute numbers are the makers' convention)
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getdevicepowerstate>
//!   (a sleeping hard disk is left asleep)

use windows::Win32::System::Power::GetDevicePowerState;
use windows::core::BOOL;

use super::dev::{Device, GENERIC_READ, GENERIC_WRITE};
use super::{le_u16, le_u32, le_u64};

// winioctl.h
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: u32 = 0x0007_00A0;
const SMART_RCV_DRIVE_DATA: u32 = 0x0007_C088;
const STORAGE_DEVICE_PROPERTY: u32 = 0;
const SEEK_PENALTY_PROPERTY: u32 = 7;
const PROTOCOL_SPECIFIC_PROPERTY: u32 = 50;
const TEMPERATURE_PROPERTY: u32 = 52;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bus {
    Nvme,
    Sata,
    Usb,
    Sas,
    Other,
}

impl Bus {
    pub fn label(self) -> &'static str {
        match self {
            Bus::Nvme => "NVMe",
            Bus::Sata => "SATA",
            Bus::Usb => "USB",
            Bus::Sas => "SAS",
            Bus::Other => "other",
        }
    }

    /// STORAGE_BUS_TYPE.
    fn of(v: u32) -> Self {
        match v {
            3 | 11 => Bus::Sata,
            7 => Bus::Usb,
            10 => Bus::Sas,
            17 => Bus::Nvme,
            _ => Bus::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Drive {
    /// Windows' disk number, as in `\\.\PhysicalDrive2` and the PhysicalDisk counters.
    pub number: u32,
    pub model: String,
    pub firmware: String,
    pub bus: Bus,
    pub size: u64,
    /// A hard disk with heads to move; `None` when the drive does not say.
    pub spinning: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Temperatures {
    /// Each sensor, °C; the first is the drive's composite temperature.
    pub sensors: Vec<i16>,
    pub warning: Option<i16>,
    pub critical: Option<i16>,
}

/// The NVMe health log (log page 2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NvmeHealth {
    /// What the drive warns about, in words; empty is healthy.
    pub warnings: Vec<&'static str>,
    pub temp_c: Option<i32>,
    /// The other sensors, °C.
    pub sensors: Vec<i32>,
    pub spare_pct: u8,
    pub spare_threshold_pct: u8,
    /// Wear, percent of the rated life (may pass 100).
    pub used_pct: u8,
    pub read_bytes: u128,
    pub written_bytes: u128,
    pub read_commands: u128,
    pub write_commands: u128,
    pub busy_minutes: u128,
    pub power_cycles: u128,
    pub power_on_hours: u128,
    pub unsafe_shutdowns: u128,
    pub media_errors: u128,
    pub error_log_entries: u128,
    /// Minutes spent above the warning and the critical temperature.
    pub warning_minutes: u32,
    pub critical_minutes: u32,
}

/// One ATA SMART attribute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attribute {
    pub id: u8,
    pub value: u8,
    pub worst: u8,
    /// The maker's failure threshold; 0 when the drive gives none.
    pub threshold: u8,
    /// 48 bits, the maker's own meaning.
    pub raw: u64,
}

/// SMART as read from an ATA drive.
#[derive(Clone, Debug, PartialEq)]
pub enum Smart {
    Read(Vec<Attribute>),
    /// The disk is spun down, and was left so.
    Asleep,
    /// Why not, in words.
    Unavailable(String),
}

fn path(n: u32) -> String {
    format!(r"\\.\PhysicalDrive{n}")
}

/// A property query (STORAGE_PROPERTY_QUERY) with extra parameter bytes.
fn property(d: &Device, id: u32, extra: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut q = Vec::with_capacity(8 + extra.len().max(4));
    q.extend(id.to_le_bytes());
    q.extend(0u32.to_le_bytes()); // PropertyStandardQuery
    q.extend(extra);
    if extra.is_empty() {
        q.extend([0u8; 4]);
    }
    d.ask(IOCTL_STORAGE_QUERY_PROPERTY, &q, out).ok()
}

/// What a drive has done since Windows started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    /// Bytes.
    pub read: u64,
    pub written: u64,
    /// How long it had nothing to do, and when that was read, in 100 ns units.
    pub idle: u64,
    pub at: u64,
}

impl Activity {
    /// Since an earlier reading: bytes read and written per second, and the share of the time
    /// it was busy (0 to 1).
    pub fn since(&self, before: &Activity) -> Option<(f64, f64, f64)> {
        let time = self.at.checked_sub(before.at).filter(|t| *t > 0)? as f64;
        let rate = |now: u64, then: u64| now.saturating_sub(then) as f64 * 1e7 / time;
        let idle = self.idle.saturating_sub(before.idle) as f64 / time;
        Some((
            rate(self.read, before.read),
            rate(self.written, before.written),
            (1.0 - idle).clamp(0.0, 1.0),
        ))
    }
}

/// What the drive with this letter has done. Asking does not wake it.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_disk_performance>
pub fn activity(letter: char) -> Option<Activity> {
    use windows::Win32::System::Ioctl::IOCTL_DISK_PERFORMANCE;
    let d = Device::open(&format!(r"\\.\{letter}:"), 0).ok()?;
    let mut b = [0u8; 96];
    let n = d.ask(IOCTL_DISK_PERFORMANCE, &[], &mut b).ok()?;
    // `DISK_PERFORMANCE`: bytes read and written, time spent reading, writing and idle, four
    // counts, when that was.
    let at = |i: usize| le_u64(b.get(..n)?, i);
    Some(Activity {
        read: at(0)?,
        written: at(8)?,
        idle: at(32)?,
        at: at(56)?,
    })
}

/// The number of the drive that a letter is on.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_storage_get_device_number>
pub fn number_of(letter: char) -> Option<u32> {
    use windows::Win32::System::Ioctl::IOCTL_STORAGE_GET_DEVICE_NUMBER;
    let d = Device::open(&format!(r"\\.\{letter}:"), 0).ok()?;
    let mut b = [0u8; 12];
    let n = d.ask(IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], &mut b).ok()?;
    le_u32(b.get(..n)?, 4)
}

/// Every drive Windows sees.
pub fn list() -> Vec<Drive> {
    let mut out = Vec::new();
    for number in 0..32 {
        let Ok(d) = Device::open(&path(number), 0) else {
            continue;
        };
        let mut b = [0u8; 1024];
        if property(&d, STORAGE_DEVICE_PROPERTY, &[], &mut b).is_none() {
            continue;
        }
        let text = |at: usize| match le_u32(&b, at) {
            Some(0) | None => String::new(),
            Some(o) => super::latin1(&b, o as usize, 256),
        };
        let (vendor, product) = (text(12), text(16));
        let mut seek = [0u8; 12];
        let spinning = property(&d, SEEK_PENALTY_PROPERTY, &[], &mut seek).map(|_| seek[8] != 0);
        let mut geo = [0u8; 256];
        let size = d
            .ask(IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut geo)
            .ok()
            .and_then(|_| le_u64(&geo, 24))
            .unwrap_or(0);
        let bus = Bus::of(le_u32(&b, 28).unwrap_or(0));
        out.push(Drive {
            number,
            model: if vendor.is_empty() || bus == Bus::Nvme || bus == Bus::Sata {
                product
            } else {
                format!("{vendor} {product}")
            },
            firmware: text(20),
            bus,
            size,
            spinning,
        });
    }
    out
}

fn parse_temperatures(b: &[u8]) -> Option<Temperatures> {
    // STORAGE_TEMPERATURE_DATA_DESCRIPTOR: 0x8000 in a field means the drive does not say.
    let t = |at: usize| le_u16(b, at).map(|v| v as i16).filter(|v| *v != i16::MIN);
    let count = le_u16(b, 12)? as usize;
    let sensors: Vec<i16> = (0..count.min(16))
        .filter_map(|i| t(24 + i * 16 + 2))
        .filter(|v| (-40..=200).contains(v))
        .collect();
    if sensors.is_empty() {
        return None;
    }
    let limit = |at: usize| t(at).filter(|v| (1..=200).contains(v));
    Some(Temperatures {
        sensors,
        critical: limit(8),
        warning: limit(10),
    })
}

/// The drive's temperature as Windows reads it (no administrator rights needed).
pub fn temperatures(number: u32) -> Option<Temperatures> {
    let d = Device::open(&path(number), 0).ok()?;
    let mut b = [0u8; 512];
    let n = property(&d, TEMPERATURE_PROPERTY, &[], &mut b)?;
    parse_temperatures(b.get(..n)?)
}

const WARNINGS: [(u8, &str); 6] = [
    (0x01, "spare space is low"),
    (0x02, "temperature out of range"),
    (0x04, "reliability is degraded"),
    (0x08, "read-only"),
    (0x10, "power-loss protection failed"),
    (0x20, "persistent memory is unreliable"),
];

fn parse_health(b: &[u8]) -> Option<NvmeHealth> {
    if b.len() < 216 {
        return None;
    }
    let u128_at = |at: usize| {
        b[at..at + 16]
            .iter()
            .rev()
            .fold(0u128, |v, x| v << 8 | *x as u128)
    };
    let celsius = |k: u16| (k > 0).then_some(k as i32 - 273);
    // Data units are thousands of 512-byte blocks.
    let unit = 512_000u128;
    Some(NvmeHealth {
        warnings: WARNINGS
            .iter()
            .filter(|(bit, _)| b[0] & bit != 0)
            .map(|(_, t)| *t)
            .collect(),
        temp_c: celsius(le_u16(b, 1)?),
        sensors: (0..8)
            .filter_map(|i| celsius(le_u16(b, 200 + i * 2)?))
            .collect(),
        spare_pct: b[3],
        spare_threshold_pct: b[4],
        used_pct: b[5],
        read_bytes: u128_at(32).saturating_mul(unit),
        written_bytes: u128_at(48).saturating_mul(unit),
        read_commands: u128_at(64),
        write_commands: u128_at(80),
        busy_minutes: u128_at(96),
        power_cycles: u128_at(112),
        power_on_hours: u128_at(128),
        unsafe_shutdowns: u128_at(144),
        media_errors: u128_at(160),
        error_log_entries: u128_at(176),
        warning_minutes: le_u32(b, 192)?,
        critical_minutes: le_u32(b, 196)?,
    })
}

/// The health log of an NVMe drive.
pub fn nvme_health(number: u32) -> Option<NvmeHealth> {
    let d = Device::open(&path(number), 0).ok()?;
    // STORAGE_PROTOCOL_SPECIFIC_DATA: NVMe (3), log page (2), page 2 (health), then where the
    // data goes: right after this 40-byte structure, 512 bytes of it. The question is as long
    // as the answer, as in Microsoft's sample.
    let mut q = Vec::with_capacity(40 + 512);
    for v in [3u32, 2, 2, 0, 40, 512, 0, 0, 0, 0] {
        q.extend(v.to_le_bytes());
    }
    q.resize(40 + 512, 0);
    let mut b = [0u8; 8 + 40 + 512];
    property(&d, PROTOCOL_SPECIFIC_PROPERTY, &q, &mut b)?;
    let at = 8 + le_u32(&b, 8 + 16)? as usize;
    parse_health(b.get(at..)?)
}

/// `SENDCMDINPARAMS` for a SMART read (ATA command 0xB0).
fn smart_command(feature: u8) -> [u8; 33] {
    let mut c = [0u8; 33];
    c[..4].copy_from_slice(&512u32.to_le_bytes());
    // IDEREGS: features, sector count, sector number, cylinder low and high, head, command.
    c[4..12].copy_from_slice(&[feature, 1, 1, 0x4F, 0xC2, 0xA0, 0xB0, 0]);
    c
}

fn parse_attributes(data: &[u8], thresholds: &[u8]) -> Vec<Attribute> {
    let limit = |id: u8| {
        (0..30)
            .filter_map(|i| thresholds.get(2 + i * 12..4 + i * 12))
            .find(|t| t[0] == id)
            .map_or(0, |t| t[1])
    };
    (0..30)
        .filter_map(|i| data.get(2 + i * 12..14 + i * 12))
        .filter(|a| a[0] != 0)
        .map(|a| Attribute {
            id: a[0],
            value: a[3],
            worst: a[4],
            threshold: limit(a[0]),
            raw: a[5..11].iter().rev().fold(0, |v, b| v << 8 | *b as u64),
        })
        .collect()
}

/// Whether the drive is spun up; asking does not wake it.
pub fn awake(number: u32) -> bool {
    let Ok(d) = Device::open(&path(number), 0) else {
        return false;
    };
    let mut on = BOOL(1);
    // SAFETY: an open device; `on` outlives the call.
    let known = unsafe { GetDevicePowerState(d.handle(), &mut on) };
    !known.as_bool() || on.as_bool()
}

/// SMART attributes of an ATA drive.
pub fn smart(number: u32) -> Smart {
    if !awake(number) {
        return Smart::Asleep;
    }
    let d = match Device::open(&path(number), GENERIC_READ | GENERIC_WRITE) {
        Ok(d) => d,
        Err(e) if e.code().0 as u32 == 0x8007_0005 => {
            return Smart::Unavailable("needs administrator rights".into());
        }
        Err(e) => return Smart::Unavailable(e.message()),
    };
    // SENDCMDOUTPARAMS: size, driver status, then the 512 bytes the drive returns.
    let mut out = [0u8; 16 + 512];
    if let Err(e) = d.ask(SMART_RCV_DRIVE_DATA, &smart_command(0xD0), &mut out) {
        return Smart::Unavailable(format!("the drive does not answer: {}", e.message()));
    }
    let mut lim = [0u8; 16 + 512];
    let _ = d.ask(SMART_RCV_DRIVE_DATA, &smart_command(0xD1), &mut lim);
    Smart::Read(parse_attributes(&out[16..], &lim[16..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_is_what_changed() {
        let a = Activity {
            read: 1000,
            written: 0,
            idle: 0,
            at: 0,
        };
        let b = Activity {
            read: 3000,
            written: 500,
            idle: 15_000_000,
            at: 20_000_000, // two seconds
        };
        assert_eq!(b.since(&a), Some((1000.0, 250.0, 0.25)));
        assert_eq!(a.since(&a), None);
    }

    /// Reads only. Every PC's first drive can be asked.
    #[test]
    fn drives_say_what_they_did() {
        if let Some(a) = activity('C') {
            assert!(a.at > 0 && a.read > 0);
        }
    }

    #[test]
    fn reads_an_nvme_health_log() {
        let mut b = vec![0u8; 512];
        b[0] = 0x04;
        b[1..3].copy_from_slice(&(273u16 + 41).to_le_bytes());
        b[3] = 100;
        b[4] = 10;
        b[5] = 3;
        b[48..56].copy_from_slice(&2_000_000u64.to_le_bytes());
        b[128..136].copy_from_slice(&1234u64.to_le_bytes());
        b[200..202].copy_from_slice(&(273u16 + 55).to_le_bytes());
        let h = parse_health(&b).unwrap();
        assert_eq!(h.temp_c, Some(41));
        assert_eq!(h.sensors, vec![55]);
        assert_eq!(h.warnings, vec!["reliability is degraded"]);
        assert_eq!(h.written_bytes, 1_024_000_000_000);
        assert_eq!(h.power_on_hours, 1234);
        assert!(parse_health(&b[..100]).is_none());
    }

    #[test]
    fn reads_ata_attributes_with_their_thresholds() {
        let (mut d, mut t) = (vec![0u8; 512], vec![0u8; 512]);
        d[2..14].copy_from_slice(&[194, 0, 0, 64, 50, 36, 0, 10, 0, 45, 0, 0]);
        d[14..26].copy_from_slice(&[5, 0, 0, 100, 100, 2, 1, 0, 0, 0, 0, 0]);
        t[2..14].copy_from_slice(&[5, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let a = parse_attributes(&d, &t);
        assert_eq!(a.len(), 2);
        assert_eq!((a[0].id, a[0].raw & 0xFF), (194, 36));
        assert_eq!((a[1].raw, a[1].threshold), (258, 10));
    }

    #[test]
    fn a_missing_temperature_is_not_zero() {
        let mut b = vec![0u8; 40];
        b[12] = 1;
        b[26..28].copy_from_slice(&0x8000u16.to_le_bytes());
        assert_eq!(parse_temperatures(&b), None);
        b[26..28].copy_from_slice(&38u16.to_le_bytes());
        assert_eq!(parse_temperatures(&b).unwrap().sensors, vec![38]);
    }

    /// Reads only; prints what this PC's drives say.
    #[test]
    fn reads_this_pcs_drives() {
        for d in list() {
            eprintln!("{d:?}\n  {:?}", temperatures(d.number));
            match d.bus {
                Bus::Nvme => eprintln!("  {:?}", nvme_health(d.number)),
                Bus::Sata => eprintln!("  awake: {}", awake(d.number)),
                _ => {}
            }
        }
    }

    /// Whatever a drive says.
    #[test]
    fn damaged_logs_do_no_harm() {
        crate::fuzz::feed(800, &[&[1; 512], &[0xFF; 40], &[0; 300]], |b| {
            let _ = (parse_temperatures(b), parse_health(b));
            parse_attributes(b, &b[b.len() / 2..]);
        });
    }
}
