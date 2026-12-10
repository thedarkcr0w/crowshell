//! What this PC is: Windows edition and build, device name, processor, memory, graphics,
//! motherboard and firmware, and displays. Read-only, on demand (Settings > System).
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getcomputernameexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getlogicalprocessorinformationex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getphysicallyinstalledsystemmemory>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-createdxgifactory1>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-querydisplayconfig>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-displayconfiggetdeviceinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellscalingapi/nf-shellscalingapi-getdpiformonitor>
//!
//! Names come from the registry keys Windows itself fills: `CurrentVersion` (edition, version,
//! build) and `HARDWARE\DESCRIPTION\System` (processor name, BIOS and board strings).

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::PCWSTR;

#[derive(Clone, Debug, Default)]
pub struct Os {
    /// "Windows 11 Pro"
    pub name: String,
    /// "25H2"
    pub version: String,
    /// "26200.7462"
    pub build: String,
    pub install_date: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Cpu {
    pub name: String,
    pub cores: u32,
    pub threads: u32,
    /// Base clock in MHz, as Windows reports it.
    pub mhz: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct Gpu {
    pub name: String,
    /// Dedicated video memory, bytes.
    pub vram: u64,
    pub shared: u64,
    pub vendor: u32,
    /// Identifies the adapter until the next restart (its `LUID`).
    pub luid: i64,
    /// PCI device and subsystem, the vendor in the lower half of each.
    pub device: u32,
    pub subsystem: u32,
    /// PCI vendor of the card's maker (ASUS 0x1043, MSI 0x1462 ...).
    pub maker: u32,
}

#[derive(Clone, Debug)]
pub struct Display {
    /// The monitor's own name (from its EDID), when it reports one.
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Refresh rate in Hz.
    pub hz: f32,
    /// Scale in percent (100, 125, 150 ...).
    pub scale: u32,
    /// "HDMI", "DisplayPort", "Internal" ...
    pub connection: &'static str,
    pub primary: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Board {
    pub system: String,
    pub board: String,
    pub bios: String,
}

fn hklm_string(sub: &str, name: &str) -> Option<String> {
    reg_string(HKEY_LOCAL_MACHINE, sub, name)
}

pub(crate) fn reg_string(root: HKEY, sub: &str, name: &str) -> Option<String> {
    let (sub, name) = (crate::wide(sub), crate::wide(name));
    let mut buf = vec![0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: NUL-terminated strings; `buf` holds `size` bytes; REG_SZ only.
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (size as usize / 2).saturating_sub(1).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn hklm_dword(sub: &str, name: &str) -> Option<u32> {
    reg_dword(HKEY_LOCAL_MACHINE, sub, name)
}

pub(crate) fn reg_dword(root: HKEY, sub: &str, name: &str) -> Option<u32> {
    let (sub, name) = (crate::wide(sub), crate::wide(name));
    let mut v = 0u32;
    let mut size = 4u32;
    // SAFETY: as above, for a REG_DWORD into a u32.
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut v as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then_some(v)
}

const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

pub fn os() -> Os {
    let build_no = hklm_string(CURRENT_VERSION, "CurrentBuild").unwrap_or_default();
    let ubr = hklm_dword(CURRENT_VERSION, "UBR");
    let mut name = hklm_string(CURRENT_VERSION, "ProductName").unwrap_or_else(|| "Windows".into());
    // ProductName still says "Windows 10" on Windows 11 (kept for compatibility); build 22000
    // and later is Windows 11.
    if build_no.parse::<u32>().is_ok_and(|b| b >= 22000) && name.contains("Windows 10") {
        name = name.replace("Windows 10", "Windows 11");
    }
    Os {
        name,
        version: hklm_string(CURRENT_VERSION, "DisplayVersion").unwrap_or_default(),
        build: match ubr {
            Some(u) => format!("{build_no}.{u}"),
            None => build_no,
        },
        install_date: hklm_dword(CURRENT_VERSION, "InstallDate").map(u64::from),
    }
}

/// The computer's name on the network.
pub fn device_name() -> String {
    use windows::Win32::System::SystemInformation::{
        ComputerNamePhysicalDnsHostname, GetComputerNameExW,
    };
    let mut buf = vec![0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units.
    match unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            Some(windows::core::PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    } {
        Ok(()) => String::from_utf16_lossy(&buf[..len as usize]),
        Err(_) => std::env::var("COMPUTERNAME").unwrap_or_default(),
    }
}

pub fn cpu() -> Cpu {
    let key = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    Cpu {
        name: hklm_string(key, "ProcessorNameString").unwrap_or_else(|| "Processor".into()),
        cores: physical_cores(),
        threads: crate::procs::processor_count(),
        mhz: hklm_dword(key, "~MHz"),
    }
}

fn physical_cores() -> u32 {
    use windows::Win32::System::SystemInformation::{
        GetLogicalProcessorInformationEx, RelationProcessorCore,
        SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    };
    let mut len = 0u32;
    // SAFETY: a size query.
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len) };
    if len == 0 {
        return 0;
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    let p = buf
        .as_mut_ptr()
        .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
    // SAFETY: the buffer is `len` bytes, 8-byte aligned.
    if unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, Some(p), &mut len) }
        .is_err()
    {
        return 0;
    }
    // Records are variable-sized, chained by their `Size` field.
    let (mut off, mut n) = (0usize, 0u32);
    let base = buf.as_ptr().cast::<u8>();
    while off + 8 <= len as usize {
        // SAFETY: `off` points at a record the call wrote; Size is at offset 4.
        let size = unsafe { core::ptr::read_unaligned(base.add(off + 4).cast::<u32>()) };
        if size == 0 {
            break;
        }
        n += 1;
        off += size as usize;
    }
    n
}

/// Installed memory (bytes), as the firmware reports it; falls back to what Windows can use.
pub fn installed_memory() -> u64 {
    use windows::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
    let mut kb = 0u64;
    // SAFETY: `kb` outlives the call.
    if unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) }.is_ok() && kb > 0 {
        return kb * 1024;
    }
    crate::procs::memory().map_or(0, |m| m.total)
}

/// Graphics adapters, hardware only (the software renderer is skipped).
pub fn gpus() -> Vec<Gpu> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };
    // SAFETY: plain factory creation.
    let Ok(f) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0.. {
        // SAFETY: enumeration ends with an error.
        let Ok(a) = (unsafe { f.EnumAdapters1(i) }) else {
            break;
        };
        // SAFETY: a live adapter.
        let Ok(d) = (unsafe { a.GetDesc1() }) else {
            continue;
        };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let n = d.Description.iter().position(|&c| c == 0).unwrap_or(128);
        out.push(Gpu {
            name: String::from_utf16_lossy(&d.Description[..n]),
            vram: d.DedicatedVideoMemory as u64,
            shared: d.SharedSystemMemory as u64,
            vendor: d.VendorId,
            luid: (d.AdapterLuid.HighPart as i64) << 32 | d.AdapterLuid.LowPart as i64,
            device: d.DeviceId << 16 | d.VendorId & 0xFFFF,
            subsystem: d.SubSysId,
            maker: d.SubSysId & 0xFFFF,
        });
    }
    out
}

pub fn board() -> Board {
    let key = r"HARDWARE\DESCRIPTION\System\BIOS";
    let join = |a: Option<String>, b: Option<String>| {
        [a, b]
            .into_iter()
            .flatten()
            .filter(|s| {
                !s.eq_ignore_ascii_case("To Be Filled By O.E.M.")
                    && !s.eq_ignore_ascii_case("System Product Name")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    Board {
        system: join(
            hklm_string(key, "SystemManufacturer"),
            hklm_string(key, "SystemProductName"),
        ),
        board: join(
            hklm_string(key, "BaseBoardManufacturer"),
            hklm_string(key, "BaseBoardProduct"),
        ),
        bios: join(
            hklm_string(key, "BIOSVersion"),
            hklm_string(key, "BIOSReleaseDate"),
        ),
    }
}

/// The memory modules, as the BIOS tells: maker and part number.
/// <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemfirmwaretable>
pub fn memory_modules() -> Vec<(String, String)> {
    use windows::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};
    // SAFETY: without a buffer it only returns the size.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    let mut buf = vec![0u8; size as usize];
    // SAFETY: the buffer's length is passed by the binding.
    let n = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut buf)) } as usize;
    // RawSMBIOSData: 8 bytes, then the table.
    buf.get(8..n).map(memory_devices).unwrap_or_default()
}

/// "Memory Device" structures (type 17) of an SMBIOS table (pure; unit tested).
/// <https://www.dmtf.org/standards/smbios>
fn memory_devices(mut t: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while t.len() >= 4 {
        let len = t[1] as usize;
        if len < 4 || len > t.len() {
            break;
        }
        let (head, rest) = t.split_at(len);
        // The strings end with two zeros.
        let Some(end) = rest.windows(2).position(|w| w == [0, 0]) else {
            break;
        };
        let strings: Vec<&[u8]> = rest[..end].split(|&b| b == 0).collect();
        let text = |at: usize| {
            let i = (*head.get(at)? as usize).checked_sub(1)?;
            let s = String::from_utf8_lossy(strings.get(i)?).trim().to_string();
            (!s.is_empty()).then_some(s)
        };
        let size = head
            .get(0x0C..0x0E)
            .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        if t[0] == 17 && size != 0 {
            out.push((
                text(0x17).unwrap_or_default(),
                text(0x1A).unwrap_or_default(),
            ));
        }
        t = &rest[end + 2..];
    }
    out
}

fn connection(tech: i32) -> &'static str {
    // DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY values.
    match tech {
        0 => "VGA",
        4 => "DVI",
        5 => "HDMI",
        10 | 11 => "DisplayPort",
        14 => "Miracast",
        15 => "Indirect",
        // DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL (0x80000000)
        i32::MIN => "Internal",
        _ => "Other",
    }
}

/// Active displays with their model names, modes and scale.
pub fn displays() -> Vec<Display> {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_MODE_INFO,
        DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
        QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    let (mut np, mut nm) = (0u32, 0u32);
    // SAFETY: out-pointers are locals.
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) }
        != ERROR_SUCCESS
    {
        return Vec::new();
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    // SAFETY: the arrays hold the counts passed.
    if unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        )
    } != ERROR_SUCCESS
    {
        return Vec::new();
    }
    paths.truncate(np as usize);
    modes.truncate(nm as usize);
    let mut out = Vec::new();
    for p in &paths {
        let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        name.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        name.header.adapterId = p.targetInfo.adapterId;
        name.header.id = p.targetInfo.id;
        // SAFETY: a complete request packet of the size it states.
        let ok = unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } == 0;
        let friendly = if ok {
            let n = name
                .monitorFriendlyDeviceName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(64);
            String::from_utf16_lossy(&name.monitorFriendlyDeviceName[..n])
        } else {
            String::new()
        };
        // SAFETY: the union member QueryDisplayConfig fills for a source.
        let idx = unsafe { p.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let src = modes
            .get(idx)
            .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            // SAFETY: infoType says this is a source mode.
            .map(|m| unsafe { m.Anonymous.sourceMode });
        let Some(src) = src else { continue };
        let r = p.targetInfo.refreshRate;
        let hz = if r.Denominator == 0 {
            0.0
        } else {
            r.Numerator as f32 / r.Denominator as f32
        };
        let (x, y) = (src.position.x, src.position.y);
        out.push(Display {
            name: if friendly.is_empty() {
                "Display".into()
            } else {
                friendly
            },
            width: src.width,
            height: src.height,
            hz,
            scale: monitor_scale(x, y),
            connection: connection(p.targetInfo.outputTechnology.0),
            primary: x == 0 && y == 0,
        });
    }
    out.sort_by_key(|d| !d.primary);
    out
}

fn monitor_scale(x: i32, y: i32) -> u32 {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    // SAFETY: plain lookups; the monitor handle needs no release.
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (0u32, 0u32);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            (dx * 100).div_ceil(96)
        } else {
            100
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_from_smbios() {
        let mut t = vec![4u8, 6, 0, 0, 1, 0]; // another structure, no strings
        t.extend([0, 0]);
        let mut m = vec![0u8; 0x1B];
        (m[0], m[1]) = (17, 0x1B);
        m[0x0C..0x0E].copy_from_slice(&16384u16.to_le_bytes());
        (m[0x17], m[0x1A]) = (1, 2);
        let module = |m: &[u8]| [m, b"Kingston KF564C32-16    "].concat();
        t.extend(module(&m));
        m[0x0C..0x0E].fill(0); // an empty slot
        t.extend(module(&m));
        let one = ("Kingston".to_string(), "KF564C32-16".to_string());
        assert_eq!(super::memory_devices(&t), [one]);
        for n in 0..t.len() {
            super::memory_devices(&t[..n]); // cut short: no panic
        }
    }

    #[test]
    fn reads_this_pc() {
        let o = os();
        assert!(o.name.starts_with("Windows"), "{o:?}");
        assert!(!o.build.is_empty());
        let c = cpu();
        assert!(c.threads >= c.cores && c.cores > 0, "{c:?}");
        assert!(installed_memory() > 1 << 30);
        assert!(!device_name().is_empty());
        let d = displays();
        assert!(!d.is_empty());
        assert!(d.iter().all(|d| d.width > 0 && d.scale >= 100));
    }
}
