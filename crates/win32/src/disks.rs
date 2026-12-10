//! Physical disks, their partitions and volumes, and how the disks are doing; changing a
//! volume's name or drive letter. Nothing here writes to a disk itself: no formatting, no
//! partitioning.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_disk_get_drive_layout_ex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_storage_query_property>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-storage_temperature_data_descriptor>
//! - <https://learn.microsoft.com/en-us/windows/win32/fileio/working-with-nvme-devices>
//! - <https://learn.microsoft.com/en-us/windows/win32/fileio/volume-management>
//!
//! Disks are opened without asking for access to their data, which needs no administrator
//! rights. A sleeping disk may have to start up: call this from a worker thread.

use std::mem::{offset_of, size_of};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BusTypeAta, BusTypeFileBackedVirtual, BusTypeMmc, BusTypeNvme, BusTypeRAID, BusTypeSas,
    BusTypeSata, BusTypeScsi, BusTypeSd, BusTypeSpaces, BusTypeUsb, BusTypeVirtual, BusTypeiScsi,
    CreateFileW, DeleteVolumeMountPointW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetLogicalDrives,
    GetVolumeInformationW, GetVolumeNameForVolumeMountPointW, GetVolumePathNamesForVolumeNameW,
    IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING, STORAGE_BUS_TYPE, SetVolumeLabelW,
    SetVolumeMountPointW,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DISK_GEOMETRY_EX, DRIVE_LAYOUT_INFORMATION_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
    IOCTL_DISK_GET_DRIVE_LAYOUT_EX, IOCTL_STORAGE_PREDICT_FAILURE, IOCTL_STORAGE_QUERY_PROPERTY,
    NVMeDataTypeLogPage, PARTITION_INFORMATION_EX, PARTITION_INFORMATION_GPT, PARTITION_STYLE_GPT,
    PARTITION_STYLE_MBR, PropertyStandardQuery, ProtocolTypeNvme, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_ID, STORAGE_PROTOCOL_SPECIFIC_DATA, STORAGE_TEMPERATURE_DATA_DESCRIPTOR,
    STORAGE_TEMPERATURE_INFO, StorageDeviceProperty, StorageDeviceProtocolSpecificProperty,
    StorageDeviceSeekPenaltyProperty, StorageDeviceTemperatureProperty, VOLUME_DISK_EXTENTS,
};
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::core::PCWSTR;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Gpt,
    Mbr,
    /// Not partitioned.
    Raw,
}

#[derive(Clone, Debug)]
pub struct Disk {
    pub number: u32,
    pub name: String,
    pub serial: String,
    /// How it is connected: "NVMe", "SATA", "USB".
    pub bus: &'static str,
    /// No moving parts, if it says.
    pub ssd: Option<bool>,
    pub removable: bool,
    pub size: u64,
    pub style: Style,
    /// What lies on it, in order, with the space between.
    pub parts: Vec<Part>,
    pub health: Health,
}

#[derive(Clone, Debug)]
pub struct Part {
    /// 0: space that belongs to no partition.
    pub number: u32,
    pub offset: u64,
    pub size: u64,
    pub kind: Kind,
    pub volume: Option<Volume>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Free,
    Data,
    Efi,
    Reserved,
    Recovery,
    Linux,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Free => "Not used by any partition",
            Kind::Data => "Data",
            Kind::Efi => "EFI system (the PC starts from it)",
            Kind::Reserved => "Reserved by Windows",
            Kind::Recovery => "Windows recovery",
            Kind::Linux => "Linux",
            Kind::Other => "Of a kind Windows does not use",
        }
    }

    fn of_gpt(g: u128) -> Self {
        match g {
            0xc12a7328_f81f_11d2_ba4b_00a0c93ec93b => Kind::Efi,
            0xe3c9e316_0b5c_4db8_817d_f92df00215ae => Kind::Reserved,
            0xebd0a0a2_b9e5_4433_87c0_68b6b72699c7 => Kind::Data,
            0xde94bba4_06d1_4d40_a16a_bfd50179d6ac => Kind::Recovery,
            0x0fc63daf_8483_4772_8e79_3d69d8477de4
            | 0x0657fd6d_a4ab_43c4_84e5_0933c84b4f4f
            | 0xe6d6d379_f507_44c2_a23c_238f2a3df928
            | 0x4f68bce3_e8cd_4db1_96e7_fbcaf984b709 => Kind::Linux,
            _ => Kind::Other,
        }
    }

    fn of_mbr(t: u8) -> Self {
        match t {
            0x01 | 0x04 | 0x06 | 0x07 | 0x0B | 0x0C | 0x0E => Kind::Data,
            0x27 => Kind::Recovery,
            0xEF => Kind::Efi,
            0x82 | 0x83 | 0x8E => Kind::Linux,
            _ => Kind::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Volume {
    /// "\\?\Volume{...}\".
    pub id: String,
    /// "C:\" and folders it is mounted in.
    pub paths: Vec<String>,
    pub label: String,
    /// "NTFS"; empty when it cannot be read (locked, or not formatted).
    pub fs: String,
    pub free: u64,
    pub total: u64,
    /// Windows runs from it.
    pub system: bool,
}

impl Volume {
    pub fn letter(&self) -> Option<char> {
        self.paths
            .iter()
            .find(|p| p.len() == 3 && p.ends_with(":\\"))
            .and_then(|p| p.chars().next())
    }
}

/// What a disk says about itself. Whatever it does not say is `None`.
#[derive(Clone, Default, Debug)]
pub struct Health {
    /// Degrees Celsius.
    pub temperature: Option<i16>,
    /// It asks for less from here on.
    pub warm: Option<i16>,
    /// It expects to fail soon (SMART).
    pub failing: Option<bool>,
    pub nvme: Option<Nvme>,
}

/// The health log of an NVMe disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Nvme {
    /// Bits: spare blocks low, too hot, unreliable, read only, backup power failed.
    pub warnings: u8,
    /// Percent.
    pub spare: u8,
    pub spare_low: u8,
    /// Of the life it was made for, percent; may go past 100.
    pub used: u8,
    pub read: u64,
    pub written: u64,
    pub hours: u64,
    pub starts: u64,
    pub unsafe_shutdowns: u64,
    pub errors: u64,
}

impl Health {
    /// What is wrong, in words; empty when nothing is known to be.
    pub fn trouble(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.failing == Some(true) {
            v.push("It expects to fail soon. Copy what is on it somewhere else.");
        }
        if let Some(n) = &self.nvme {
            for (bit, words) in [
                (0, "It has few spare blocks left."),
                (1, "It is, or was, too hot."),
                (
                    2,
                    "It is no longer reliable. Copy what is on it somewhere else.",
                ),
                (3, "It can only be read. Copy what is on it somewhere else."),
                (4, "Its backup power failed."),
            ] {
                if n.warnings >> bit & 1 == 1 {
                    v.push(words);
                }
            }
            if n.used >= 100 {
                v.push("It is past the life it was made for.");
            }
        }
        if let (Some(t), Some(w)) = (self.temperature, self.warm)
            && w > 0
            && t >= w
        {
            v.push("It is too hot.");
        }
        v
    }

    /// Whether it says anything about its health at all.
    pub fn known(&self) -> bool {
        self.failing.is_some() || self.nvme.is_some()
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: owned and open; closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Opens a device to ask it things, without access to its data.
fn open(path: &str) -> crate::Result<Handle> {
    let w = crate::wide(path);
    // SAFETY: NUL-terminated path; no security attributes or template.
    unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map(Handle)
}

/// Asks a device something: the bytes of its answer, at most `room`.
fn ask(h: &Handle, code: u32, question: &[u8], room: usize) -> crate::Result<Vec<u8>> {
    let mut out = vec![0u8; room];
    let mut n = 0u32;
    // SAFETY: an open handle; both buffers have the sizes passed and outlive the call, which
    // is synchronous. Windows copies to and from them, so they need no alignment.
    unsafe {
        DeviceIoControl(
            h.0,
            code,
            (!question.is_empty()).then_some(question.as_ptr().cast()),
            question.len() as u32,
            Some(out.as_mut_ptr().cast()),
            room as u32,
            Some(&mut n),
            None,
        )?;
    }
    out.truncate(n as usize);
    Ok(out)
}

fn le<const N: usize>(b: &[u8], at: usize) -> Option<[u8; N]> {
    b.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    le(b, at).map(u32::from_le_bytes)
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    le(b, at).map(u64::from_le_bytes)
}

fn i16_at(b: &[u8], at: usize) -> Option<i16> {
    le(b, at).map(i16::from_le_bytes)
}

/// A GUID as the number its text form stands for.
fn guid_at(b: &[u8], at: usize) -> Option<u128> {
    let a = u32_at(b, at)? as u128;
    let [b0, b1, c0, c1] = le(b, at + 4)?;
    let x = u16::from_le_bytes([b0, b1]) as u128;
    let y = u16::from_le_bytes([c0, c1]) as u128;
    let rest = u64::from_be_bytes(le(b, at + 8)?) as u128;
    Some(a << 96 | x << 80 | y << 64 | rest)
}

/// The NUL-terminated text at an offset; 0 means there is none.
fn text_at(b: &[u8], at: u32) -> String {
    if at == 0 {
        return String::new();
    }
    let b = b.get(at as usize..).unwrap_or(&[]);
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).trim().to_string()
}

fn query(h: &Handle, property: STORAGE_PROPERTY_ID, room: usize) -> crate::Result<Vec<u8>> {
    let mut q = [0u8; 12];
    q[..4].copy_from_slice(&property.0.to_le_bytes());
    q[4..8].copy_from_slice(&PropertyStandardQuery.0.to_le_bytes());
    ask(h, IOCTL_STORAGE_QUERY_PROPERTY, &q, room)
}

/// Whether a drive of this PC ("c:\\", or a folder another is mounted in, with "\\" at the end)
/// has no moving parts, and so does several things at once as fast as one. False if that can't
/// be told.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-device_seek_penalty_descriptor>
pub fn no_seeks(volume: &str) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
    let (w, mut name) = (crate::wide(volume), [0u16; 64]);
    // SAFETY: NUL-terminated path; the buffer is passed with its length.
    let known = unsafe {
        GetDriveTypeW(PCWSTR(w.as_ptr())) == DRIVE_FIXED
            && GetVolumeNameForVolumeMountPointW(PCWSTR(w.as_ptr()), &mut name).is_ok()
    };
    let n = name.iter().position(|&c| c == 0).unwrap_or(0);
    let name = String::from_utf16_lossy(&name[..n]);
    known
        && open(name.trim_end_matches('\\'))
            .and_then(|h| query(&h, StorageDeviceSeekPenaltyProperty, 16))
            .is_ok_and(|b| b.get(8) == Some(&0))
}

/// How busy the disks are, read every now and then.
#[derive(Default)]
pub struct Load {
    /// The disks' numbers, and of each how long it had nothing to do until the last reading,
    /// and when that was (100 ns).
    disks: Vec<(u32, i64, i64)>,
    readings: u32,
}

impl Load {
    /// Disks are looked for at every so many readings.
    const LOOK: u32 = 30;

    /// What share of the time since the last reading the busiest disk was busy, percent;
    /// `None` at the first one, and when Windows doesn't count.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_disk_performance>
    pub fn sample(&mut self) -> Option<f32> {
        use windows::Win32::System::Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE};
        let look = self.readings.is_multiple_of(Self::LOOK);
        self.readings = self.readings.wrapping_add(1);
        let numbers: Vec<u32> = match look {
            true => (0..32).collect(),
            false => self.disks.iter().map(|d| d.0).collect(),
        };
        let mut most: Option<f32> = None;
        let mut now = Vec::with_capacity(numbers.len());
        for n in numbers {
            // Opened anew each time: a handle that stays would keep a disk from being ejected.
            let answer = open(&format!(r"\\.\PhysicalDrive{n}"))
                .and_then(|h| ask(&h, IOCTL_DISK_PERFORMANCE, &[], 128));
            let Ok(b) = answer else { continue };
            let (Some(idle), Some(at)) = (
                u64_at(&b, offset_of!(DISK_PERFORMANCE, IdleTime)),
                u64_at(&b, offset_of!(DISK_PERFORMANCE, QueryTime)),
            ) else {
                continue;
            };
            let (idle, at) = (idle as i64, at as i64);
            if let Some(last) = self.disks.iter().find(|d| d.0 == n)
                && at > last.2
            {
                let share = (idle - last.1) as f32 / (at - last.2) as f32;
                let busy = (100.0 * (1.0 - share)).clamp(0.0, 100.0);
                most = Some(most.map_or(busy, |m| m.max(busy)));
            }
            now.push((n, idle, at));
        }
        self.disks = now;
        most
    }
}

/// Every disk.
pub fn list() -> Vec<Disk> {
    let volumes = volumes();
    // Numbers have gaps when disks were unplugged.
    (0..64).filter_map(|n| read(n, &volumes)).collect()
}

fn read(number: u32, volumes: &[(u32, u64, Volume)]) -> Option<Disk> {
    let h = open(&format!(r"\\.\PhysicalDrive{number}")).ok()?;
    let d = query(&h, StorageDeviceProperty, 1024).unwrap_or_default();
    let at = |field: usize| u32_at(&d, field).unwrap_or(0);
    let maker = text_at(
        &d,
        at(offset_of!(STORAGE_DEVICE_DESCRIPTOR, VendorIdOffset)),
    );
    let product = text_at(
        &d,
        at(offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset)),
    );
    let name = format!("{maker} {product}").trim().to_string();
    let bus = STORAGE_BUS_TYPE(at(offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType)) as i32);
    let size = ask(&h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], 512)
        .ok()
        .and_then(|b| u64_at(&b, offset_of!(DISK_GEOMETRY_EX, DiskSize)))
        .unwrap_or(0);
    // Room for far more partitions than a disk has.
    let room =
        size_of::<DRIVE_LAYOUT_INFORMATION_EX>() + 255 * size_of::<PARTITION_INFORMATION_EX>();
    let layout = ask(&h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], room).unwrap_or_default();
    let (style, mut parts) = layout_of(&layout, size);
    for p in &mut parts {
        p.volume = volumes
            .iter()
            .find(|(disk, offset, _)| *disk == number && *offset == p.offset && p.number > 0)
            .map(|v| v.2.clone());
    }
    Some(Disk {
        number,
        name: if name.is_empty() {
            format!("Disk {number}")
        } else {
            name
        },
        serial: text_at(
            &d,
            at(offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset)),
        ),
        bus: match bus {
            b if b == BusTypeNvme => "NVMe",
            b if b == BusTypeSata || b == BusTypeAta => "SATA",
            b if b == BusTypeUsb => "USB",
            b if b == BusTypeSd || b == BusTypeMmc => "Memory card",
            b if b == BusTypeSas || b == BusTypeScsi => "SCSI",
            b if b == BusTypeRAID => "RAID",
            b if b == BusTypeSpaces => "Storage Spaces",
            b if b == BusTypeVirtual || b == BusTypeFileBackedVirtual => "Virtual disk",
            b if b == BusTypeiScsi => "Network (iSCSI)",
            _ => "Disk",
        },
        ssd: query(&h, StorageDeviceSeekPenaltyProperty, 16)
            .ok()
            .and_then(|b| b.get(8).map(|seeks| *seeks == 0)),
        removable: d
            .get(offset_of!(STORAGE_DEVICE_DESCRIPTOR, RemovableMedia))
            .is_some_and(|b| *b != 0),
        size,
        style,
        parts,
        health: health(&h, bus == BusTypeNvme),
    })
}

/// The partitions in `IOCTL_DISK_GET_DRIVE_LAYOUT_EX`'s answer, with the space between them
/// (pure; unit tested).
fn layout_of(b: &[u8], disk: u64) -> (Style, Vec<Part>) {
    const ENTRY: usize = size_of::<PARTITION_INFORMATION_EX>();
    let style = match u32_at(b, 0).map(|s| s as i32) {
        Some(s) if s == PARTITION_STYLE_GPT.0 => Style::Gpt,
        Some(s) if s == PARTITION_STYLE_MBR.0 => Style::Mbr,
        _ => Style::Raw,
    };
    let mut parts = Vec::new();
    let count = u32_at(b, 4).unwrap_or(0) as usize;
    let first = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    let inner = offset_of!(PARTITION_INFORMATION_EX, Anonymous);
    for i in 0..count.min(256) {
        let Some(e) = b.get(first + i * ENTRY..first + (i + 1) * ENTRY) else {
            break;
        };
        let at = |f| u64_at(e, f).unwrap_or(0);
        let size = at(offset_of!(PARTITION_INFORMATION_EX, PartitionLength));
        let number = u32_at(e, offset_of!(PARTITION_INFORMATION_EX, PartitionNumber)).unwrap_or(0);
        let kind = match style {
            Style::Gpt => Kind::of_gpt(
                guid_at(
                    e,
                    inner + offset_of!(PARTITION_INFORMATION_GPT, PartitionType),
                )
                .unwrap_or(0),
            ),
            // An entry without a number is empty, or the box other partitions lie in.
            _ if number == 0 || size == 0 => continue,
            _ => Kind::of_mbr(e[inner]),
        };
        parts.push(Part {
            number,
            offset: at(offset_of!(PARTITION_INFORMATION_EX, StartingOffset)),
            size,
            kind,
            volume: None,
        });
    }
    parts.sort_by_key(|p| p.offset);
    // Space of no partition, when it is more than what alignment leaves.
    const SMALL: u64 = 8 << 20;
    if style != Style::Raw {
        let mut gaps = Vec::new();
        let mut end = 0;
        for (offset, size) in parts.iter().map(|p| (p.offset, p.size)).chain([(disk, 0)]) {
            if offset > end + SMALL {
                gaps.push(Part {
                    number: 0,
                    offset: end,
                    size: offset - end,
                    kind: Kind::Free,
                    volume: None,
                });
            }
            end = end.max(offset + size);
        }
        parts.extend(gaps);
        parts.sort_by_key(|p| p.offset);
    }
    (style, parts)
}

fn health(h: &Handle, nvme: bool) -> Health {
    let mut out = Health::default();
    if let Ok(b) = query(h, StorageDeviceTemperatureProperty, 512) {
        let info = offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, TemperatureInfo)
            + offset_of!(STORAGE_TEMPERATURE_INFO, Temperature);
        out.temperature = i16_at(&b, info).filter(|t| (-40..=150).contains(t) && *t != 0);
        let w = offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, WarningTemperature);
        out.warm = i16_at(&b, w).filter(|t| (30..=150).contains(t));
    }
    if nvme {
        out.nvme = health_log(h).as_deref().and_then(nvme_health);
    } else if let Ok(b) = ask(h, IOCTL_STORAGE_PREDICT_FAILURE, &[], 516) {
        out.failing = u32_at(&b, 0).map(|v| v != 0);
    }
    out
}

/// Log page 2 of an NVMe disk.
fn health_log(h: &Handle) -> Option<Vec<u8>> {
    const DATA: usize = size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>();
    const LOG: u32 = 512;
    const HEALTH_INFO: u32 = 2;
    // A STORAGE_PROPERTY_QUERY whose parameters are a STORAGE_PROTOCOL_SPECIFIC_DATA.
    let mut q = vec![0u8; 8 + DATA];
    let mut put = |at: usize, v: u32| q[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(0, StorageDeviceProtocolSpecificProperty.0 as u32);
    put(4, PropertyStandardQuery.0 as u32);
    put(
        8 + offset_of!(STORAGE_PROTOCOL_SPECIFIC_DATA, ProtocolType),
        ProtocolTypeNvme.0 as u32,
    );
    put(
        8 + offset_of!(STORAGE_PROTOCOL_SPECIFIC_DATA, DataType),
        NVMeDataTypeLogPage.0 as u32,
    );
    put(
        8 + offset_of!(STORAGE_PROTOCOL_SPECIFIC_DATA, ProtocolDataRequestValue),
        HEALTH_INFO,
    );
    let (offset, length) = (
        8 + offset_of!(STORAGE_PROTOCOL_SPECIFIC_DATA, ProtocolDataOffset),
        8 + offset_of!(STORAGE_PROTOCOL_SPECIFIC_DATA, ProtocolDataLength),
    );
    put(offset, DATA as u32);
    put(length, LOG);
    let b = ask(h, IOCTL_STORAGE_QUERY_PROPERTY, &q, 8 + DATA + LOG as usize).ok()?;
    let at = 8 + u32_at(&b, offset)? as usize;
    b.get(at..at + LOG as usize).map(<[u8]>::to_vec)
}

/// Reads an NVMe health log (NVM Express specification, log page 02h; pure, unit tested).
fn nvme_health(b: &[u8]) -> Option<Nvme> {
    if b.len() < 192 {
        return None;
    }
    // Counters are 16 bytes; 8 are more than enough. Units of data are 1000 x 512 bytes.
    let n = |at| u64_at(b, at).unwrap_or(0);
    Some(Nvme {
        warnings: b[0],
        spare: b[3],
        spare_low: b[4],
        used: b[5],
        read: n(32).saturating_mul(512_000),
        written: n(48).saturating_mul(512_000),
        starts: n(112),
        hours: n(128),
        unsafe_shutdowns: n(144),
        errors: n(160),
    })
}

/// Every volume, with the disk and the offset it starts at.
fn volumes() -> Vec<(u32, u64, Volume)> {
    let mut ids = Vec::new();
    let mut buf = [0u16; 64];
    let name = |b: &[u16]| {
        let n = b.iter().position(|&u| u == 0).unwrap_or(b.len());
        String::from_utf16_lossy(&b[..n])
    };
    // SAFETY: the binding passes the buffer's length (names have 49 characters and a NUL);
    // the search is closed below.
    unsafe {
        let Ok(search) = FindFirstVolumeW(&mut buf) else {
            return Vec::new();
        };
        loop {
            ids.push(name(&buf));
            if FindNextVolumeW(search, &mut buf).is_err() {
                break;
            }
        }
        let _ = FindVolumeClose(search);
    }
    let windows = windows_drive();
    let mut out = Vec::new();
    for id in ids {
        let Ok(h) = open(id.trim_end_matches('\\')) else {
            continue;
        };
        let Ok(b) = ask(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], 1024) else {
            continue;
        };
        let first = offset_of!(VOLUME_DISK_EXTENTS, Extents);
        let (Some(disk), Some(offset)) = (u32_at(&b, first), u64_at(&b, first + 8)) else {
            continue;
        };
        let v = volume(id, &windows);
        out.push((disk, offset, v));
    }
    out
}

/// "C:\".
fn windows_drive() -> String {
    let mut buf = [0u16; 260];
    // SAFETY: the binding passes the buffer's length.
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    String::from_utf16_lossy(&buf[..n.min(3)])
}

fn volume(id: String, windows: &str) -> Volume {
    let w = crate::wide(&id);
    let mut paths = vec![0u16; 1024];
    let mut n = 0u32;
    let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
    // SAFETY: NUL-terminated name with a trailing backslash, as documented; the bindings pass
    // the buffers' lengths.
    let (got_paths, got_info) = unsafe {
        let name = PCWSTR(w.as_ptr());
        (
            GetVolumePathNamesForVolumeNameW(name, Some(&mut paths), &mut n).is_ok(),
            GetVolumeInformationW(name, Some(&mut label), None, None, None, Some(&mut fs)).is_ok(),
        )
    };
    let text = |b: &[u16]| {
        let n = b.iter().position(|&u| u == 0).unwrap_or(b.len());
        String::from_utf16_lossy(&b[..n])
    };
    let paths: Vec<String> = if got_paths {
        paths[..(n as usize).min(paths.len())]
            .split(|&u| u == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    } else {
        Vec::new()
    };
    let (free, total) = crate::files::free_space(&id).unwrap_or((0, 0));
    Volume {
        system: paths.iter().any(|p| p.eq_ignore_ascii_case(windows)),
        id,
        paths,
        label: if got_info {
            text(&label)
        } else {
            String::new()
        },
        fs: if got_info { text(&fs) } else { String::new() },
        free,
        total,
    }
}

// --- Changes --------------------------------------------------------------------------------

/// The drive letters nothing uses.
pub fn free_letters() -> Vec<char> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    ('C'..='Z')
        .filter(|c| mask >> (*c as u32 - 'A' as u32) & 1 == 0)
        .collect()
}

/// Names a volume. Administrators only, for disks that stay in the PC.
pub fn set_label(volume: &Volume, label: &str) -> crate::Result<()> {
    let (id, label) = (crate::wide(&volume.id), crate::wide(label));
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { SetVolumeLabelW(PCWSTR(id.as_ptr()), PCWSTR(label.as_ptr())) }
}

/// Gives a volume another drive letter. Programs that know it by the old one lose it, so
/// not for the volume Windows runs from (which Windows refuses too). Administrators only.
pub fn set_letter(volume: &Volume, letter: char) -> crate::Result<()> {
    use windows::Win32::Foundation::E_INVALIDARG;
    if volume.system || !free_letters().contains(&letter) {
        return Err(E_INVALIDARG.into());
    }
    let id = crate::wide(&volume.id);
    let mount = |letter: char| {
        let path = crate::wide(&format!("{letter}:\\"));
        // SAFETY: NUL-terminated strings that outlive the call.
        unsafe { SetVolumeMountPointW(PCWSTR(path.as_ptr()), PCWSTR(id.as_ptr())) }
    };
    let old = volume.letter();
    if let Some(old) = old {
        let path = crate::wide(&format!("{old}:\\"));
        // SAFETY: as above. A volume has one letter: the old one goes first.
        unsafe { DeleteVolumeMountPointW(PCWSTR(path.as_ptr()))? };
    }
    mount(letter).inspect_err(|_| {
        if let Some(old) = old {
            let _ = mount(old);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drives_without_moving_parts() {
        // Whatever they are, asking does no harm, and what isn't there has none.
        for d in ["c", "d", "e", "f", "g"] {
            println!("{d}: {}", no_seeks(&format!("{d}:\\")));
        }
        assert!(!no_seeks("nowhere") && !no_seeks(""));
    }

    #[test]
    fn layouts_are_read() {
        let entry = size_of::<PARTITION_INFORMATION_EX>();
        let first = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
        let mut b = vec![0u8; first + 2 * entry];
        b[0] = 1; // GPT
        b[4] = 2; // two partitions
        let mut put = |i: usize, offset: u64, size: u64, number: u8, kind: [u8; 16]| {
            let at = first + i * entry;
            b[at + 8..at + 16].copy_from_slice(&offset.to_le_bytes());
            b[at + 16..at + 24].copy_from_slice(&size.to_le_bytes());
            b[at + 24] = number;
            let inner = at + offset_of!(PARTITION_INFORMATION_EX, Anonymous);
            b[inner..inner + 16].copy_from_slice(&kind);
        };
        let efi = [
            0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e,
            0xc9, 0x3b,
        ];
        const MB: u64 = 1 << 20;
        put(1, MB, 100 * MB, 1, efi);
        put(0, 300 * MB, 500 * MB, 2, [0; 16]);
        let (style, p) = layout_of(&b, 800 * MB);
        assert_eq!(style, Style::Gpt);
        let kinds: Vec<_> = p.iter().map(|p| (p.kind, p.size / MB)).collect();
        assert_eq!(
            kinds,
            [(Kind::Efi, 100), (Kind::Free, 199), (Kind::Other, 500)]
        );
        assert_eq!(layout_of(&[], 5).0, Style::Raw);
    }

    #[test]
    fn nvme_logs_are_read() {
        let mut b = vec![0u8; 512];
        b[0] = 0b100;
        (b[3], b[4], b[5]) = (100, 10, 3);
        b[48] = 2;
        b[128] = 77;
        let n = nvme_health(&b).unwrap();
        assert_eq!(
            (n.spare, n.used, n.written, n.hours),
            (100, 3, 1_024_000, 77)
        );
        let h = Health {
            nvme: Some(n),
            ..Default::default()
        };
        assert_eq!(h.trouble().len(), 1);
        assert!(nvme_health(&b[..100]).is_none());
    }

    /// Reads only.
    #[test]
    fn disks_are_busy_or_not() {
        let mut l = Load::default();
        assert_eq!(l.sample(), None);
        std::thread::sleep(std::time::Duration::from_millis(60));
        let busy = l.sample();
        println!("{busy:?}");
        assert!(busy.is_none_or(|b| (0.0..=100.0).contains(&b)));
    }

    /// Reading changes nothing; the disk Windows runs from is there.
    #[test]
    fn lists_disks() {
        let all = list();
        assert!(all.iter().any(|d| {
            d.size > 0
                && d.parts
                    .iter()
                    .any(|p| p.volume.as_ref().is_some_and(|v| v.system))
        }));
        assert!(!free_letters().contains(&'C'));
    }
}
