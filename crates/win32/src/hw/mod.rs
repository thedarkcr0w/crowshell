//! Hardware information for Tasks' Sensors page: what Windows and the drivers publish to
//! ordinary programs, through documented interfaces only. No kernel driver, nothing written.
//!
//! - [`pdh`]: performance counters (any path, values and wildcard arrays)
//! - [`gpu`]: NVIDIA's NVML in full, and the graphics kernel's per-adapter figures (WDDM)
//! - [`cpu`]: caches, topology, instruction sets, microcode, pinning a thread
//! - [`smbios`]: memory modules, processor socket, board and firmware from the firmware table
//! - [`drive`]: drive identity, temperature, NVMe health log, ATA SMART attributes
//! - [`shared`]: sensors another program has already read (HWiNFO, MSI Afterburner, Core Temp)
//! - [`wmi`]: WMI queries (LibreHardwareMonitor's sensors, device guard, command lines)
//! - [`net`]: interface counters, ping, connections per process
//! - [`usb`], [`monitor`], [`firmware`]: what is plugged in and how the PC started
//! - [`proc`]: per-process facts beyond `procs` (modules, objects, elevation, package...)
//!
//! Everything blocks for as long as the hardware takes to answer: worker threads only.

pub mod cpu;
pub(crate) mod dev;
pub mod drive;
pub mod firmware;
pub mod gpu;
pub mod monitor;
pub mod net;
pub mod pdh;
pub mod proc;
pub mod shared;
pub mod smbios;
pub mod usb;
pub mod wmi;

/// Little-endian reads from a raw structure; `None` past its end.
pub(crate) fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

pub(crate) fn le_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

pub(crate) fn le_u64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

pub(crate) fn le_f32(b: &[u8], at: usize) -> Option<f32> {
    le_u32(b, at).map(f32::from_bits)
}

pub(crate) fn le_f64(b: &[u8], at: usize) -> Option<f64> {
    le_u64(b, at).map(f64::from_bits)
}

/// A NUL-terminated single-byte string in a fixed field, read as Latin-1 (which is what the
/// programs that publish such fields use for "°C").
pub(crate) fn latin1(b: &[u8], at: usize, len: usize) -> String {
    let field = b.get(at..(at + len).min(b.len())).unwrap_or_default();
    field
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as char)
        .collect::<String>()
        .trim()
        .to_string()
}
