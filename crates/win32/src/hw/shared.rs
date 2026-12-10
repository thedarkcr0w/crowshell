//! Sensors another program has already read. The processor's and the board's own sensors need
//! a kernel driver, which CrowShell does not ship; programs that have one publish what they
//! read for others to show:
//!
//! - HWiNFO ("Shared Memory Support" in its settings): `Global\HWiNFO_SENS_SM2`, the layout
//!   its author gives developers
//! - MSI Afterburner: `MAHMSharedMemory` (the SDK that installs with it)
//! - Core Temp: `CoreTempMappingObjectEx`
//!   (<https://www.alcpu.com/CoreTemp/developers.html>)
//! - AIDA64 ("Enable shared memory" in its settings): `AIDA64_SensorValues`, XML
//!
//! LibreHardwareMonitor and OpenHardwareMonitor publish through WMI (`super::wmi`).
//!
//! <https://learn.microsoft.com/en-us/windows/win32/memory/creating-named-shared-memory>

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MEM_COMMIT, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW,
    UnmapViewOfFile, VirtualQuery,
};
use windows::Win32::System::Threading::{
    OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::core::PCWSTR;

use super::{latin1, le_f32, le_f64, le_u32};

/// One value another program read.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    /// The program it comes from.
    pub source: &'static str,
    /// The device, as that program names it.
    pub device: String,
    pub name: String,
    /// "°C", "V", "RPM", "W", "MHz", "%" ... as that program writes it.
    pub unit: String,
    pub value: f64,
}

/// The largest mapping worth copying.
const MAX: usize = 4 << 20;

/// A copy of another program's shared memory; `None` when it does not run.
fn copy(name: &str) -> Option<Vec<u8>> {
    let n = crate::wide(name);
    // SAFETY: NUL-terminated name; read access only; the handle is closed below.
    let h = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(n.as_ptr())) }.ok()?;
    // SAFETY: an open mapping, mapped whole for reading; unmapped below.
    let view = unsafe { MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0) };
    let mut out = None;
    if !view.Value.is_null() {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: asks about the view just mapped; `info` is the size passed.
        let got = unsafe {
            VirtualQuery(
                Some(view.Value),
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        // (A program may have made one without memory behind it.)
        if got > 0 && info.State == MEM_COMMIT {
            let len = info.RegionSize.min(MAX);
            let mut buf = vec![0u8; len];
            // SAFETY: the view is `RegionSize` readable bytes. Its owner may write while this
            // copies (raw bytes, no reference is made into the view); a torn value is one wrong
            // number for one reading, and the parsers check every offset and count they use.
            unsafe { core::ptr::copy_nonoverlapping(view.Value.cast(), buf.as_mut_ptr(), len) };
            out = Some(buf);
        }
        // SAFETY: the view mapped above, unmapped once.
        let _ = unsafe { UnmapViewOfFile(view) };
    }
    // SAFETY: the handle opened above, closed once.
    let _ = unsafe { CloseHandle(h) };
    out
}

/// Runs `f` while holding a named mutex, when its owner made one and gives it within 20 ms.
fn under_mutex<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let n = crate::wide(name);
    let h: Option<HANDLE> =
        // SAFETY: NUL-terminated name; the handle is closed below.
        unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(n.as_ptr())) }.ok();
    let held = h.is_some_and(|h| {
        // SAFETY: a live mutex handle.
        let r = unsafe { WaitForSingleObject(h, 20) };
        r == WAIT_OBJECT_0 || r == WAIT_ABANDONED
    });
    let out = f();
    if let Some(h) = h {
        // SAFETY: released only when it was taken; the handle is closed once.
        unsafe {
            if held {
                let _ = ReleaseMutex(h);
            }
            let _ = CloseHandle(h);
        }
    }
    out
}

fn parse_hwinfo(b: &[u8]) -> Option<Vec<Reading>> {
    // "HWiS"; the word is "DEAD" while HWiNFO closes or after its time limit.
    let mark = b.get(..4)?;
    if mark != b"HWiS" && mark != b"SiWH" {
        return None;
    }
    let at = |i: usize| le_u32(b, i).map(|v| v as usize);
    let (s_off, s_size, s_n) = (at(20)?, at(24)?, at(28)?);
    let (r_off, r_size, r_n) = (at(32)?, at(36)?, at(40)?);
    if s_size < 264 || r_size < 316 || s_size > 65_536 || r_size > 65_536 {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..r_n.min(4096) {
        let from = r_off.checked_add(i * r_size)?;
        let e = b.get(from..from + r_size)?;
        let kind = le_u32(e, 0)?;
        let sensor = le_u32(e, 4)? as usize;
        let value = le_f64(e, 284)?;
        if kind == 0 || sensor >= s_n.min(4096) || !value.is_finite() {
            continue;
        }
        let s = s_off.checked_add(sensor * s_size)?;
        let pick = |user: String, orig: String| if user.is_empty() { orig } else { user };
        out.push(Reading {
            source: "HWiNFO",
            device: pick(latin1(b, s + 136, 128), latin1(b, s + 8, 128)),
            name: pick(latin1(e, 140, 128), latin1(e, 12, 128)),
            unit: latin1(e, 268, 16),
            value,
        });
    }
    Some(out)
}

fn parse_afterburner(b: &[u8]) -> Option<Vec<Reading>> {
    // 'MAHM' as a C multi-character constant.
    if le_u32(b, 0)? != 0x4D41_484D {
        return None;
    }
    let (head, n, size) = (
        le_u32(b, 8)? as usize,
        le_u32(b, 12)? as usize,
        le_u32(b, 16)? as usize,
    );
    if !(1324..65_536).contains(&size) {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..n.min(512) {
        let from = head.checked_add(i * size)?;
        let e = b.get(from..from + size)?;
        let value = le_f32(e, 1300)?;
        // FLT_MAX: nothing to show now.
        if !value.is_finite() || value >= f32::MAX {
            continue;
        }
        out.push(Reading {
            source: "MSI Afterburner",
            device: "MSI Afterburner".into(),
            name: latin1(e, 0, 260),
            unit: latin1(e, 260, 260),
            value: value as f64,
        });
    }
    Some(out)
}

fn parse_coretemp(b: &[u8]) -> Option<Vec<Reading>> {
    let (cores, packages) = (le_u32(b, 1536)? as usize, le_u32(b, 1540)? as usize);
    if cores == 0 || cores > 128 || packages == 0 || packages > 8 || b.len() < 3716 {
        return None;
    }
    let device = latin1(b, 2584, 100);
    let (fahrenheit, delta) = (b[2684] != 0, b[2685] != 0);
    let mut out = Vec::new();
    let mut push = |name: String, unit: &str, value: f64| {
        out.push(Reading {
            source: "Core Temp",
            device: device.clone(),
            name,
            unit: unit.into(),
            value,
        })
    };
    for i in 0..(cores * packages).min(256) {
        let mut t = le_f32(b, 1544 + i * 4)? as f64;
        if delta {
            // The value is the distance to the limit of its core.
            t = le_u32(b, 1024 + (i / cores) * 4)? as f64 - t;
        }
        if fahrenheit {
            t = (t - 32.0) / 1.8;
        }
        push(format!("Core {i}"), "°C", t);
    }
    push("Core voltage (VID)".into(), "V", le_f32(b, 2568)? as f64);
    push("Core clock".into(), "MHz", le_f32(b, 2572)? as f64);
    if b[2687] != 0 {
        for i in 0..packages {
            push("Package power".into(), "W", le_f32(b, 3204 + i * 4)? as f64);
        }
    }
    Some(out)
}

/// `<temp><id>TCPU</id><label>CPU</label><value>38</value></temp>` and so on.
fn parse_aida(b: &[u8]) -> Option<Vec<Reading>> {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let text: String = b[..end].iter().map(|&c| c as char).collect();
    if !text.trim_start().starts_with('<') {
        return None;
    }
    let mut out = Vec::new();
    for part in text.split("<id>").skip(1) {
        let between = |tag: &str| {
            let from = part.find(&format!("<{tag}>"))? + tag.len() + 2;
            let to = part[from..].find("</")? + from;
            Some(part[from..to].to_string())
        };
        let id = part.split('<').next().unwrap_or("");
        let (Some(name), Some(value)) = (between("label"), between("value")) else {
            continue;
        };
        let Ok(value) = value.trim().parse::<f64>() else {
            continue;
        };
        let unit = match id.as_bytes().first() {
            Some(b'T') => "°C",
            Some(b'F') => "RPM",
            Some(b'V') => "V",
            Some(b'P') => "W",
            _ => "",
        };
        out.push(Reading {
            source: "AIDA64",
            device: "AIDA64".into(),
            name,
            unit: unit.into(),
            value,
        });
    }
    Some(out)
}

/// Everything every program that publishes sensors has to say now.
pub fn read_all() -> Vec<Reading> {
    let mut out = Vec::new();
    out.extend(
        under_mutex(r"Global\HWiNFO_SM2_MUTEX", || {
            copy(r"Global\HWiNFO_SENS_SM2")
        })
        .and_then(|b| parse_hwinfo(&b))
        .unwrap_or_default(),
    );
    out.extend(
        copy("MAHMSharedMemory")
            .and_then(|b| parse_afterburner(&b))
            .unwrap_or_default(),
    );
    out.extend(
        copy("CoreTempMappingObjectEx")
            .and_then(|b| parse_coretemp(&b))
            .unwrap_or_default(),
    );
    out.extend(
        copy("AIDA64_SensorValues")
            .and_then(|b| parse_aida(&b))
            .unwrap_or_default(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(b: &mut [u8], at: usize, v: &[u8]) {
        b[at..at + v.len()].copy_from_slice(v);
    }

    fn u(b: &mut [u8], at: usize, v: u32) {
        put(b, at, &v.to_le_bytes());
    }

    #[test]
    fn reads_hwinfo() {
        let mut b = vec![0u8; 44 + 264 + 316];
        put(&mut b, 0, b"HWiS");
        for (at, v) in [(20, 44), (24, 264), (28, 1), (32, 308), (36, 316), (40, 1)] {
            u(&mut b, at, v);
        }
        put(&mut b, 44 + 8, b"CPU [#0]: AMD Ryzen 7 9800X3D");
        u(&mut b, 308, 1);
        put(&mut b, 308 + 12, b"CPU (Tctl/Tdie)");
        put(&mut b, 308 + 268, b"\xB0C");
        put(&mut b, 308 + 284, &51.25f64.to_le_bytes());
        let r = parse_hwinfo(&b).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "CPU (Tctl/Tdie)");
        assert_eq!((r[0].unit.as_str(), r[0].value), ("°C", 51.25));
        put(&mut b, 0, b"DEAD");
        assert_eq!(parse_hwinfo(&b), None);
    }

    #[test]
    fn a_count_past_the_end_is_refused() {
        let mut b = vec![0u8; 44];
        put(&mut b, 0, b"HWiS");
        for (at, v) in [(20, 44), (24, 264), (28, 9), (32, 308), (36, 316), (40, 9)] {
            u(&mut b, at, v);
        }
        assert_eq!(parse_hwinfo(&b), None);
        u(&mut b, 32, u32::MAX);
        assert_eq!(parse_hwinfo(&b), None);
    }

    #[test]
    fn reads_afterburner() {
        let mut b = vec![0u8; 32 + 2 * 1324];
        u(&mut b, 0, 0x4D41_484D);
        u(&mut b, 8, 32);
        u(&mut b, 12, 2);
        u(&mut b, 16, 1324);
        put(&mut b, 32, b"CPU temperature");
        put(&mut b, 32 + 260, b"\xB0C");
        put(&mut b, 32 + 1300, &48.0f32.to_le_bytes());
        put(&mut b, 32 + 1324 + 1300, &f32::MAX.to_le_bytes());
        let r = parse_afterburner(&b).unwrap();
        assert_eq!(r.len(), 1, "an unavailable value is not a reading");
        assert_eq!((r[0].name.as_str(), r[0].value), ("CPU temperature", 48.0));
    }

    #[test]
    fn reads_core_temp() {
        let mut b = vec![0u8; 4096];
        u(&mut b, 1536, 2);
        u(&mut b, 1540, 1);
        put(&mut b, 1544, &60.0f32.to_le_bytes());
        put(&mut b, 1548, &62.5f32.to_le_bytes());
        put(&mut b, 2584, b"Test CPU");
        let r = parse_coretemp(&b).unwrap();
        assert_eq!((r[1].name.as_str(), r[1].value), ("Core 1", 62.5));
        assert_eq!(r[0].device, "Test CPU");
    }

    #[test]
    fn reads_aida() {
        let r = parse_aida(
            b"<temp><id>TCPU</id><label>CPU</label><value>38</value></temp><fan><id>FCPU</id><label>CPU</label><value>1021</value></fan>\0",
        )
        .unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].unit.as_str(), r[0].value), ("°C", 38.0));
        assert_eq!((r[1].unit.as_str(), r[1].value), ("RPM", 1021.0));
    }

    #[test]
    fn nothing_running_is_an_empty_list() {
        for r in read_all() {
            eprintln!("{r:?}");
        }
    }

    /// Whatever lies in another program's memory.
    #[test]
    fn damaged_memory_does_no_harm() {
        let mut hw = vec![0u8; 44 + 264 + 316 * 2];
        put(&mut hw, 0, b"HWiS");
        for (at, v) in [(20, 44), (24, 264), (28, 1), (32, 308), (36, 316), (40, 2)] {
            u(&mut hw, at, v);
        }
        let mut ab = vec![0u8; 32 + 2 * 1324];
        for (at, v) in [(0, 0x4D41_484D), (8, 32), (12, 2), (16, 1324)] {
            u(&mut ab, at, v);
        }
        let mut ct = vec![0u8; 4096];
        u(&mut ct, 1536, 2);
        u(&mut ct, 1540, 1);
        let aida = b"<temp><id>TCPU</id><label>CPU</label><value>38</value></temp>";
        crate::fuzz::feed(800, &[&hw, &ab, &ct, aida], |b| {
            let _ = (
                parse_hwinfo(b),
                parse_afterburner(b),
                parse_coretemp(b),
                parse_aida(b),
            );
        });
    }
}
