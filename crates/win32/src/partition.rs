//! Formatting, making, resizing and deleting partitions, through Windows' storage management
//! (WMI). **What is on a partition is gone after some of these**: whoever calls them asked
//! the user twice.
//!
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/msft-volume>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/msft-volume-format>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/msft-partition>
//! - <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/msft-disk-createpartition>
//!
//! A [`Target`] says which disk and which partition of it are meant, by more than their
//! numbers. Everything here reads the disks again first, and refuses when what is there now
//! is not exactly what the user saw, or when Windows or the PC's start needs it.
//!
//! Administrators only. Blocks: worker threads in an apartment only.

use std::time::{Duration, Instant};

use crate::disks::{self, Disk, Kind, Part, Style};
use crate::hw::wmi::{Given, Value, Wmi};

const STORAGE: &str = r"root\Microsoft\Windows\Storage";
const MB: u64 = 1 << 20;

/// What is meant, as the user saw it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Target {
    disk: u32,
    name: String,
    serial: String,
    size: u64,
    /// Where a partition (or free space) starts and how long it is.
    part: Option<(u64, u64)>,
}

impl Target {
    pub fn disk(d: &Disk) -> Self {
        Self {
            disk: d.number,
            name: d.name.clone(),
            serial: d.serial.clone(),
            size: d.size,
            part: None,
        }
    }

    pub fn part(d: &Disk, p: &Part) -> Self {
        Self {
            part: Some((p.offset, p.size)),
            ..Self::disk(d)
        }
    }

    /// It, as it is now, among the disks there are. (Pure; unit tested.)
    fn find<'a>(&self, all: &'a [Disk]) -> Result<(&'a Disk, Option<&'a Part>), String> {
        let changed = || "The disks have changed. Look again before you go on.".to_string();
        let disk = all
            .iter()
            .find(|d| d.number == self.disk)
            .filter(|d| d.name == self.name && d.serial == self.serial && d.size == self.size)
            .ok_or_else(changed)?;
        let Some((offset, size)) = self.part else {
            return Ok((disk, None));
        };
        let part = disk
            .parts
            .iter()
            .find(|p| p.offset == offset && p.size == size)
            .ok_or_else(changed)?;
        Ok((disk, Some(part)))
    }
}

/// Why a partition must stay as it is. (Pure; unit tested.)
fn protected(d: &Disk, p: &Part) -> Option<&'static str> {
    let windows = p.volume.as_ref().is_some_and(|v| v.system);
    match p.kind {
        _ if windows => Some("Windows runs from it."),
        Kind::Efi => Some("The PC starts from it."),
        Kind::Reserved => Some("Windows needs it."),
        Kind::Recovery => Some("Windows repairs itself from it."),
        // An old-style disk starts from a small partition that looks like any other.
        _ if d.style == Style::Mbr
            && holds_windows(d)
            && p.volume.as_ref().is_none_or(|v| v.letter().is_none()) =>
        {
            Some("The PC may start from it.")
        }
        _ => None,
    }
}

fn holds_windows(d: &Disk) -> bool {
    let mut volumes = d.parts.iter().filter_map(|p| p.volume.as_ref());
    volumes.any(|v| v.system)
}

/// What can be done to a partition from here: nothing, with the reason.
pub fn why_not(d: &Disk, p: &Part) -> Option<&'static str> {
    protected(d, p)
}

/// The file systems a partition can be formatted with.
pub const FILE_SYSTEMS: [&str; 3] = ["NTFS", "exFAT", "FAT32"];

/// What a code of storage management's means.
/// <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/msft-partition-resize>
fn words(code: u32) -> String {
    let w = match code {
        1 => "this disk can't do that",
        2 | 4 => "it failed, and Windows doesn't say why",
        3 => "it took too long",
        5 => "Windows doesn't take that size or name",
        6 | 42000 => "it is in use",
        40000 => "there is not enough room",
        40001 | 0x80041003 => "that needs administrator rights",
        41000 => "the disk is not set up yet",
        41001 => "the disk is set up already",
        41002 => "the disk can only be read",
        41003 => "the disk is turned off",
        42007 => "it can't be made that small: something that can't be moved is in the way",
        42008 => "check the drive for errors first",
        42009 => "Windows doesn't know the file system on it",
        42010 => "Windows needs it",
        43001 => "Windows can't use that file system here",
        _ => return format!("Windows says error {code}"),
    };
    w.to_string()
}

fn call(
    wmi: &Wmi,
    class: &str,
    path: &str,
    method: &str,
    args: &[(&str, Given<'_>)],
    outs: &[&str],
) -> Result<Vec<Value>, String> {
    let r = wmi
        .run(class, path, method, args, outs)
        .map_err(|e| e.message())?;
    match (r.code, r.message) {
        (0, _) => Ok(r.outs),
        (_, Some(m)) if !m.trim().is_empty() => Err(m.trim().to_string()),
        (c, _) => Err(words(c)),
    }
}

fn connect() -> Result<Wmi, String> {
    Wmi::connect(STORAGE).map_err(|e| e.message())
}

/// The path of the one object of `class` that `is` says it is.
fn object(
    wmi: &Wmi,
    class: &str,
    props: &[&str],
    is: impl Fn(&[Value]) -> bool,
) -> Result<String, String> {
    let mut all = vec!["__PATH"];
    all.extend(props);
    let rows = wmi
        .query(&format!("SELECT * FROM {class}"), &all)
        .map_err(|e| e.message())?;
    let mut found = rows.iter().filter(|r| is(&r[1..]));
    match (found.next(), found.next()) {
        (Some(r), None) => r[0].text().map(str::to_string),
        _ => None,
    }
    .ok_or_else(|| "Windows doesn't know this part of the disk.".to_string())
}

fn number_is(v: &Value, n: u64) -> bool {
    // 64-bit numbers are texts, which lose nothing.
    match v {
        Value::Text(t) => t.parse() == Ok(n),
        v => v.number() == Some(n as f64),
    }
}

fn big(v: &Value) -> Option<u64> {
    match v {
        Value::Text(t) => t.parse().ok(),
        v => v.number().map(|n| n as u64),
    }
}

fn partition_path(wmi: &Wmi, disk: u32, offset: u64) -> Result<String, String> {
    object(wmi, "MSFT_Partition", &["DiskNumber", "Offset"], |r| {
        number_is(&r[0], disk as u64) && number_is(&r[1], offset)
    })
}

fn disk_path(wmi: &Wmi, disk: u32) -> Result<String, String> {
    object(wmi, "MSFT_Disk", &["Number"], |r| {
        number_is(&r[0], disk as u64)
    })
}

fn volume_path(wmi: &Wmi, id: &str) -> Result<String, String> {
    object(wmi, "MSFT_Volume", &["Path"], |r| {
        r[0].text().is_some_and(|p| p.eq_ignore_ascii_case(id))
    })
}

/// The target's partition, when it may be changed.
fn changeable(t: &Target, all: &[Disk]) -> Result<Part, String> {
    let (disk, part) = t.find(all)?;
    let part = part
        .filter(|p| p.number > 0)
        .ok_or("No partition is there.")?;
    match protected(disk, part) {
        Some(why) => Err(why.to_string()),
        None => Ok(part.clone()),
    }
}

/// Formats a partition: **everything on it is gone**. `full` also looks for bad places,
/// which takes long.
pub fn format(t: &Target, fs: &str, label: &str, full: bool) -> Result<(), String> {
    if !FILE_SYSTEMS.contains(&fs) {
        return Err(words(43001));
    }
    let part = changeable(t, &disks::list())?;
    let volume = part.volume.ok_or("Windows has no drive there.")?;
    format_volume(&connect()?, &volume.id, fs, label, full)
}

fn format_volume(wmi: &Wmi, id: &str, fs: &str, label: &str, full: bool) -> Result<(), String> {
    let path = volume_path(wmi, id)?;
    let args = [
        ("FileSystem", Given::Text(fs)),
        ("FileSystemLabel", Given::Text(label)),
        ("Full", Given::Yes(full)),
    ];
    call(wmi, "MSFT_Volume", &path, "Format", &args, &[]).map(|_| ())
}

/// Deletes a partition: **everything on it is gone**.
pub fn delete(t: &Target) -> Result<(), String> {
    let part = changeable(t, &disks::list())?;
    let wmi = connect()?;
    let path = partition_path(&wmi, t.disk, part.offset)?;
    call(&wmi, "MSFT_Partition", &path, "DeleteObject", &[], &[]).map(|_| ())
}

/// The smallest and largest size a partition can be given; nothing on it is lost either way.
pub fn limits(t: &Target) -> Result<(u64, u64), String> {
    let all = disks::list();
    let (_, part) = t.find(&all)?;
    let part = part.ok_or("No partition is there.")?;
    let wmi = connect()?;
    let path = partition_path(&wmi, t.disk, part.offset)?;
    let outs = ["SizeMin", "SizeMax"];
    let v = call(
        &wmi,
        "MSFT_Partition",
        &path,
        "GetSupportedSize",
        &[],
        &outs,
    )?;
    match (big(&v[0]), big(&v[1])) {
        (Some(a), Some(b)) => Ok((a, b)),
        _ => Err(words(2)),
    }
}

/// Makes a partition larger or smaller; what is on it stays. Windows' own may be resized
/// too, as everywhere; the small ones the PC starts and repairs itself from may not.
pub fn resize(t: &Target, size: u64) -> Result<(), String> {
    let all = disks::list();
    let (disk, part) = t.find(&all)?;
    let part = part
        .filter(|p| p.number > 0)
        .ok_or("No partition is there.")?;
    let windows = part.volume.as_ref().is_some_and(|v| v.system);
    if let Some(why) = protected(disk, part).filter(|_| !windows) {
        return Err(why.to_string());
    }
    let (least, most) = limits(t)?;
    let size = size / MB * MB;
    if size < least || size > most {
        return Err("It can't be that size.".into());
    }
    let wmi = connect()?;
    let path = partition_path(&wmi, t.disk, part.offset)?;
    let args = [("Size", Given::Big(size))];
    call(&wmi, "MSFT_Partition", &path, "Resize", &args, &[]).map(|_| ())
}

/// Where a partition in free space goes: its start, and the most it can be. (Pure; unit
/// tested.)
fn room(offset: u64, size: u64) -> (u64, u64) {
    let start = offset.max(MB).next_multiple_of(MB);
    // The end of a disk keeps its second list of partitions.
    let end = (offset + size).saturating_sub(MB) / MB * MB;
    (start, end.saturating_sub(start))
}

/// The most a new partition in this free space can be.
pub fn most(p: &Part) -> u64 {
    room(p.offset, p.size).1
}

/// Makes a partition in free space, gives it a letter and formats it.
pub fn create(t: &Target, size: u64, fs: &str, label: &str) -> Result<(), String> {
    if !FILE_SYSTEMS.contains(&fs) {
        return Err(words(43001));
    }
    let all = disks::list();
    let (_, part) = t.find(&all)?;
    let part = part
        .filter(|p| p.kind == Kind::Free)
        .ok_or("It is not free.")?;
    let (start, most) = room(part.offset, part.size);
    let size = size.min(most) / MB * MB;
    if size < 8 * MB {
        return Err(words(40000));
    }
    let wmi = connect()?;
    let path = disk_path(&wmi, t.disk)?;
    let args = [
        ("Size", Given::Big(size)),
        ("Offset", Given::Big(start)),
        ("AssignDriveLetter", Given::Yes(true)),
    ];
    call(&wmi, "MSFT_Disk", &path, "CreatePartition", &args, &[])?;
    // Windows makes the drive of it in its own time.
    let until = Instant::now() + Duration::from_secs(15);
    let volume = loop {
        let all = disks::list();
        let found = all
            .iter()
            .filter(|d| d.number == t.disk && d.serial == t.serial)
            .flat_map(|d| &d.parts)
            .find(|p| p.number > 0 && p.offset == start)
            .and_then(|p| p.volume.clone());
        if found.is_some() || Instant::now() >= until {
            break found;
        }
        std::thread::sleep(Duration::from_millis(400));
    };
    let volume = volume.ok_or("The partition is there, but it could not be formatted.")?;
    format_volume(&wmi, &volume.id, fs, label, false)
        .map_err(|e| format!("The partition is there, but it could not be formatted: {e}"))
}

/// Sets up a disk that has no partitions yet, with the current kind of list for them (GPT).
pub fn initialize(t: &Target) -> Result<(), String> {
    const GPT: u32 = 2;
    let all = disks::list();
    let (disk, _) = t.find(&all)?;
    if disk.style != Style::Raw || !disk.parts.is_empty() || disk.size == 0 {
        return Err(words(41001));
    }
    let wmi = connect()?;
    let path = disk_path(&wmi, t.disk)?;
    let args = [("PartitionStyle", Given::Number(GPT))];
    call(&wmi, "MSFT_Disk", &path, "Initialize", &args, &[]).map(|_| ())
}

/// Groups of disks that work as one (Storage Spaces): name, how it is, size.
/// <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/msft-storagepool>
pub fn pools() -> Vec<(String, &'static str, u64)> {
    let Ok(wmi) = connect() else {
        return Vec::new();
    };
    let rows = wmi.query(
        "SELECT * FROM MSFT_StoragePool WHERE IsPrimordial = FALSE",
        &["FriendlyName", "HealthStatus", "Size"],
    );
    let pool = |r: Vec<Value>| {
        let health = match r[1].number() {
            Some(0.0) => "Healthy",
            Some(1.0) => "Needs attention",
            Some(2.0) => "Broken",
            _ => "Windows doesn't say how it is",
        };
        Some((r[0].text()?.to_string(), health, big(&r[2]).unwrap_or(0)))
    };
    rows.unwrap_or_default()
        .into_iter()
        .filter_map(pool)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disks::{Health, Volume};

    fn disk(parts: Vec<Part>) -> Disk {
        Disk {
            number: 1,
            name: "Maker Model".into(),
            serial: "123".into(),
            bus: "SATA",
            ssd: None,
            removable: false,
            size: 1000 * MB,
            style: Style::Gpt,
            parts,
            health: Health::default(),
        }
    }

    fn part(offset: u64, size: u64, kind: Kind, system: Option<bool>) -> Part {
        Part {
            number: if kind == Kind::Free { 0 } else { 1 },
            offset: offset * MB,
            size: size * MB,
            kind,
            volume: system.map(|system| Volume {
                id: "v".into(),
                paths: vec!["D:\\".into()],
                label: String::new(),
                fs: "NTFS".into(),
                free: 0,
                total: 0,
                system,
            }),
        }
    }

    #[test]
    fn only_what_the_user_saw_is_changed() {
        let d = disk(vec![part(1, 100, Kind::Data, Some(false))]);
        let t = Target::part(&d, &d.parts[0]);
        assert!(changeable(&t, std::slice::from_ref(&d)).is_ok());
        // Another disk under the same number, or a partition of another size.
        let mut other = d.clone();
        other.serial = "124".into();
        assert!(changeable(&t, &[other]).is_err());
        let mut other = d.clone();
        other.parts[0].size += 1;
        assert!(changeable(&t, &[other]).is_err());
        assert!(changeable(&Target::disk(&d), std::slice::from_ref(&d)).is_err());
        assert!(changeable(&t, &[]).is_err());
    }

    #[test]
    fn what_the_pc_needs_stays() {
        for (kind, system) in [
            (Kind::Data, Some(true)),
            (Kind::Efi, None),
            (Kind::Reserved, None),
            (Kind::Recovery, Some(false)),
            (Kind::Free, None),
        ] {
            let d = disk(vec![part(1, 100, kind, system)]);
            let t = Target::part(&d, &d.parts[0]);
            assert!(
                changeable(&t, std::slice::from_ref(&d)).is_err(),
                "{kind:?}"
            );
        }
        let mut d = disk(vec![
            part(1, 100, Kind::Data, None),
            part(200, 500, Kind::Data, Some(true)),
        ]);
        d.style = Style::Mbr;
        let t = Target::part(&d, &d.parts[0]);
        assert!(changeable(&t, std::slice::from_ref(&d)).is_err());
    }

    #[test]
    fn new_partitions_fit_their_space() {
        assert_eq!(room(0, 100 * MB), (MB, 98 * MB));
        assert_eq!(room(5 * MB + 1, 10 * MB), (6 * MB, 8 * MB));
        assert_eq!(room(0, MB), (MB, 0));
    }

    /// Reads only.
    #[test]
    #[ignore]
    fn finds_this_pcs_partitions() {
        let _com = crate::com::init_mta().unwrap();
        let wmi = connect().unwrap();
        for d in disks::list() {
            println!("{} {:?}", d.name, disk_path(&wmi, d.number));
            for p in d.parts.iter().filter(|p| p.number > 0) {
                println!("  {:?}", partition_path(&wmi, d.number, p.offset));
                if let Some(v) = &p.volume {
                    println!("  {:?}", volume_path(&wmi, &v.id));
                }
            }
        }
        println!("{:?}", pools());
    }
}
