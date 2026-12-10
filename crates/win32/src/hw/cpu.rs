//! The processor: caches and topology, instruction sets, microcode, and placing a thread on
//! one logical processor for a measurement.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getlogicalprocessorinformationex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-cache_relationship>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setthreadgroupaffinity>

use windows::Win32::System::SystemInformation::{
    GROUP_AFFINITY, GetLogicalProcessorInformationEx, RelationAll,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadGroupAffinity, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

use super::{le_u16, le_u32, le_u64};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheKind {
    Unified,
    Instruction,
    Data,
    Other,
}

/// Caches of one level and kind; `count` of them, each `size` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cache {
    pub level: u8,
    pub kind: CacheKind,
    pub size: u32,
    pub line: u16,
    /// Ways; 255 is fully associative.
    pub ways: u8,
    pub count: u32,
}

/// One logical processor: its group, its number in the group, and its physical core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Logical {
    pub group: u16,
    pub number: u8,
    pub core: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Topology {
    pub caches: Vec<Cache>,
    pub packages: u32,
    pub numa_nodes: u32,
    pub cores: u32,
    pub logical: Vec<Logical>,
}

impl Topology {
    /// The largest data or unified cache of a level.
    pub fn cache(&self, level: u8) -> Option<Cache> {
        self.caches
            .iter()
            .filter(|c| c.level == level && c.kind != CacheKind::Instruction)
            .max_by_key(|c| c.size)
            .copied()
    }
}

/// Reads the records `GetLogicalProcessorInformationEx` writes.
fn parse(b: &[u8]) -> Topology {
    let mut t = Topology::default();
    let mut off = 0;
    while let (Some(kind), Some(size)) = (le_u32(b, off), le_u32(b, off + 4)) {
        let size = size as usize;
        if size < 8 || off + size > b.len() {
            break;
        }
        let r = &b[off..off + size];
        match kind {
            // RelationProcessorCore: one record per core, its logical processors in a mask.
            0 => {
                let groups = le_u16(r, 30).unwrap_or(0) as usize;
                for g in 0..groups {
                    let (Some(mask), Some(group)) =
                        (le_u64(r, 32 + g * 16), le_u16(r, 40 + g * 16))
                    else {
                        break;
                    };
                    for bit in 0..64u8 {
                        if mask >> bit & 1 == 1 {
                            t.logical.push(Logical {
                                group,
                                number: bit,
                                core: t.cores,
                            });
                        }
                    }
                }
                t.cores += 1;
            }
            1 => t.numa_nodes += 1,
            // RelationCache
            2 if size >= 20 => {
                let kind = match le_u32(r, 16) {
                    Some(0) => CacheKind::Unified,
                    Some(1) => CacheKind::Instruction,
                    Some(2) => CacheKind::Data,
                    _ => CacheKind::Other,
                };
                let c = Cache {
                    level: r[8],
                    ways: r[9],
                    line: le_u16(r, 10).unwrap_or(0),
                    size: le_u32(r, 12).unwrap_or(0),
                    kind,
                    count: 1,
                };
                match t.caches.iter_mut().find(|o| {
                    (o.level, o.kind, o.size, o.ways) == (c.level, c.kind, c.size, c.ways)
                }) {
                    Some(o) => o.count += 1,
                    None => t.caches.push(c),
                }
            }
            3 => t.packages += 1,
            _ => {}
        }
        off += size;
    }
    t.caches.sort_by_key(|c| (c.level, c.kind as u8));
    t.logical.sort_by_key(|l| (l.group, l.number));
    t
}

pub fn topology() -> Topology {
    let mut len = 0u32;
    // SAFETY: a size query.
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationAll, None, &mut len) };
    if len == 0 {
        return Topology::default();
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: the buffer is `len` bytes, 8-byte aligned for the records.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(RelationAll, Some(buf.as_mut_ptr().cast()), &mut len)
    };
    if ok.is_err() {
        return Topology::default();
    }
    let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_le_bytes()).collect();
    parse(&bytes[..(len as usize).min(bytes.len())])
}

/// Instruction sets this processor offers, the ones programs ask about.
pub fn instruction_sets() -> Vec<&'static str> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut v = Vec::new();
        macro_rules! check {
            ($($f:tt => $name:literal),* $(,)?) => {
                $(if std::arch::is_x86_feature_detected!($f) { v.push($name); })*
            };
        }
        check!(
            "sse" => "SSE", "sse2" => "SSE2", "sse3" => "SSE3", "ssse3" => "SSSE3",
            "sse4.1" => "SSE4.1", "sse4.2" => "SSE4.2", "sse4a" => "SSE4a", "avx" => "AVX",
            "avx2" => "AVX2", "fma" => "FMA3", "f16c" => "F16C",
            "avx512f" => "AVX-512F", "avx512bw" => "AVX-512BW", "avx512vl" => "AVX-512VL",
            "avx512vnni" => "AVX-512 VNNI", "avx512bf16" => "AVX-512 BF16",
            "avxvnni" => "AVX-VNNI",
            "aes" => "AES", "vaes" => "VAES", "pclmulqdq" => "PCLMUL", "sha" => "SHA",
            "bmi1" => "BMI1", "bmi2" => "BMI2", "adx" => "ADX", "popcnt" => "POPCNT",
            "rdrand" => "RDRAND", "rdseed" => "RDSEED",
        );
        v
    }
    #[cfg(not(target_arch = "x86_64"))]
    Vec::new()
}

/// Whether a hypervisor runs underneath (a virtual machine, or Hyper-V and the Windows
/// features built on it), and its name.
pub fn hypervisor() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::__cpuid;
        if __cpuid(1).ecx >> 31 & 1 == 0 {
            return None;
        }
        let r = __cpuid(0x4000_0000);
        let b: Vec<u8> = [r.ebx, r.ecx, r.edx]
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .filter(|c| c.is_ascii_graphic() || *c == b' ')
            .collect();
        let id = String::from_utf8_lossy(&b).trim().to_string();
        Some(if id == "Microsoft Hv" {
            "Hyper-V".into()
        } else {
            id
        })
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

/// "0x0B404032", the microcode Windows or the firmware loaded; `None` when not published.
pub fn microcode() -> Option<String> {
    let b = reg_binary(
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "Update Revision",
    )?;
    // Intel fills eight bytes with the revision in the upper half; AMD fills four.
    let v = if b.len() >= 8 {
        le_u32(&b, 4).filter(|v| *v != 0).or(le_u32(&b, 0))
    } else {
        le_u32(&b, 0)
    }?;
    Some(format!("0x{v:08X}"))
}

/// "AMD64 Family 26 Model 68 Stepping 0".
pub fn identifier() -> Option<String> {
    crate::sysinfo::reg_string(
        windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "Identifier",
    )
}

pub(super) fn reg_binary(sub: &str, name: &str) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW};
    use windows::core::PCWSTR;
    let (sub, name) = (crate::wide(sub), crate::wide(name));
    let mut buf = vec![0u8; 1024];
    let mut size = buf.len() as u32;
    // SAFETY: NUL-terminated strings; `buf` holds `size` bytes; REG_BINARY only.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then(|| {
        buf.truncate(size as usize);
        buf
    })
}

/// Keeps the calling thread on one logical processor until it ends.
pub fn pin_this_thread(l: Logical) -> bool {
    let a = GROUP_AFFINITY {
        Mask: 1usize << l.number,
        Group: l.group,
        ..Default::default()
    };
    // SAFETY: the calling thread's own handle; `a` outlives the call.
    unsafe { SetThreadGroupAffinity(GetCurrentThread(), &a, None) }.as_bool()
}

/// Raises the calling thread above every ordinary thread, for a measurement of well under a
/// second on one processor. (This thread only: never the process's priority class.)
pub fn raise_this_thread() -> bool {
    // SAFETY: the calling thread's own handle.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_processor() {
        let t = topology();
        assert!(t.cores > 0 && t.packages > 0 && t.numa_nodes > 0);
        assert!(t.logical.len() >= t.cores as usize);
        assert!(
            t.cache(1)
                .is_some_and(|c| c.size >= 8 * 1024 && c.line >= 16)
        );
        eprintln!("{t:?}");
        eprintln!(
            "{:?} {:?} {:?} {:?}",
            instruction_sets(),
            hypervisor(),
            microcode(),
            identifier()
        );
    }

    #[test]
    fn a_damaged_record_ends_the_list() {
        let t = parse(&[0, 0, 0, 0, 4, 0, 0, 0]);
        assert_eq!(t.cores, 0);
        assert!(parse(&[]).caches.is_empty());
    }

    /// Whatever records there are.
    #[test]
    fn damaged_records_do_no_harm() {
        let mut core = vec![0u8; 48];
        (core[4], core[30], core[32]) = (48, 1, 3);
        let mut cache = vec![0u8; 52];
        (cache[0], cache[4], cache[8]) = (2, 52, 1);
        let whole = [core.clone(), cache, core].concat();
        crate::fuzz::feed(800, &[&whole], |b| drop(parse(b)));
    }
}
