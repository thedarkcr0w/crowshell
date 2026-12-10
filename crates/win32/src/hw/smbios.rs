//! What the firmware says about the PC (SMBIOS): memory modules, the processor's socket, the
//! board and the firmware itself. Serial numbers are not read.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemfirmwaretable>
//! - DMTF DSP0134, the SMBIOS reference specification (types 0, 2, 4, 9, 16, 17)

use windows::Win32::System::SystemInformation::{FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable};

use super::{le_u16, le_u32, le_u64};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Module {
    /// "DIMM 1", "P0 CHANNEL A".
    pub slot: String,
    pub bank: String,
    /// Bytes; 0 is an empty slot.
    pub size: u64,
    /// "DDR5".
    pub kind: &'static str,
    pub form: &'static str,
    /// The module's own rating and what it runs at, MT/s.
    pub speed: Option<u32>,
    pub configured: Option<u32>,
    /// Configured voltage, volts.
    pub volts: Option<f32>,
    pub maker: String,
    pub part: String,
    pub ranks: Option<u8>,
    pub ecc: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub version: (u8, u8),
    pub bios_vendor: String,
    pub bios_version: String,
    pub bios_date: String,
    pub board_maker: String,
    pub board: String,
    pub board_version: String,
    pub socket: String,
    pub cpu_max_mhz: Option<u32>,
    pub modules: Vec<Module>,
    /// Memory slots, filled or not, and the most memory the board takes.
    pub slots: u32,
    pub max_memory: Option<u64>,
    /// Expansion slots: (name, in use).
    pub expansion: Vec<(String, bool)>,
}

fn memory_kind(t: u8) -> &'static str {
    match t {
        0x12 => "DDR",
        0x13 | 0x14 => "DDR2",
        0x18 => "DDR3",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x20 => "HBM",
        0x21 => "HBM2",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        _ => "memory",
    }
}

fn form(t: u8) -> &'static str {
    match t {
        0x09 => "DIMM",
        0x0B => "soldered row",
        0x0D => "SODIMM",
        0x10 => "die",
        0x11 => "CAMM",
        _ => "",
    }
}

/// Blank for the fillers board makers leave.
fn real(s: String) -> String {
    const FILLERS: [&str; 6] = [
        "default string",
        "to be filled by o.e.m.",
        "unknown",
        "not specified",
        "none",
        "x.x",
    ];
    if FILLERS.contains(&s.to_lowercase().as_str()) {
        String::new()
    } else {
        s
    }
}

/// Reads the structures. `table` starts after the eight-byte `RawSMBIOSData` header.
pub fn parse(version: (u8, u8), table: &[u8]) -> Info {
    let mut out = Info {
        version,
        ..Default::default()
    };
    let mut off = 0;
    while off + 4 <= table.len() {
        let kind = table[off];
        let len = table[off + 1] as usize;
        if len < 4 || off + len > table.len() || kind == 127 {
            break;
        }
        let s = &table[off..off + len];
        // The strings follow, each NUL-terminated, the set ended by an empty one.
        let mut end = off + len;
        let mut strings: Vec<String> = Vec::new();
        while end < table.len() && table[end] != 0 {
            let Some(n) = table[end..].iter().position(|&c| c == 0) else {
                end = table.len();
                break;
            };
            strings.push(
                String::from_utf8_lossy(&table[end..end + n])
                    .trim()
                    .to_string(),
            );
            end += n + 1;
        }
        let next = if strings.is_empty() { end + 2 } else { end + 1 };
        let text = |at: usize| -> String {
            match s.get(at) {
                Some(0) | None => String::new(),
                Some(&i) => real(strings.get(i as usize - 1).cloned().unwrap_or_default()),
            }
        };
        let byte = |at: usize| s.get(at).copied();
        match kind {
            0 => {
                out.bios_vendor = text(4);
                out.bios_version = text(5);
                out.bios_date = text(8);
            }
            2 if out.board.is_empty() => {
                out.board_maker = text(4);
                out.board = text(5);
                out.board_version = text(6);
            }
            4 if out.socket.is_empty() => {
                out.socket = text(4);
                out.cpu_max_mhz = le_u16(s, 0x14).filter(|v| *v > 0).map(u32::from);
            }
            9 => {
                let name = text(4);
                if !name.is_empty() {
                    out.expansion.push((name, byte(7) == Some(4)));
                }
            }
            // Memory array, system memory only.
            16 if byte(5) == Some(3) => {
                out.slots += le_u16(s, 0x0D).unwrap_or(0) as u32;
                let kb = le_u32(s, 0x07).unwrap_or(0);
                let max = if kb == 0x8000_0000 {
                    le_u64(s, 0x0F).unwrap_or(0)
                } else {
                    kb as u64 * 1024
                };
                if max > 0 {
                    out.max_memory = Some(out.max_memory.unwrap_or(0) + max);
                }
            }
            17 => {
                let size = match le_u16(s, 0x0C) {
                    Some(0) | Some(0xFFFF) | None => 0,
                    Some(0x7FFF) => (le_u32(s, 0x1C).unwrap_or(0) as u64 & 0x7FFF_FFFF) << 20,
                    Some(v) if v & 0x8000 != 0 => (v as u64 & 0x7FFF) << 10,
                    Some(v) => (v as u64) << 20,
                };
                let speed = |at: usize, ext: usize| match le_u16(s, at) {
                    Some(0) | None => None,
                    Some(0xFFFF) => le_u32(s, ext),
                    Some(v) => Some(v as u32),
                };
                out.modules.push(Module {
                    slot: text(0x10),
                    bank: text(0x11),
                    size,
                    kind: memory_kind(byte(0x12).unwrap_or(0)),
                    form: form(byte(0x0E).unwrap_or(0)),
                    speed: speed(0x15, 0x54),
                    configured: speed(0x20, 0x58),
                    volts: le_u16(s, 0x26)
                        .filter(|v| *v > 0)
                        .map(|mv| mv as f32 / 1000.0),
                    maker: text(0x17),
                    part: text(0x1A),
                    ranks: byte(0x1B).map(|a| a & 0xF).filter(|r| *r > 0),
                    ecc: match (le_u16(s, 0x08), le_u16(s, 0x0A)) {
                        (Some(total), Some(data)) => {
                            total != 0xFFFF && data != 0xFFFF && data >= 64 && total > data
                        }
                        _ => false,
                    },
                });
            }
            _ => {}
        }
        off = next;
    }
    out
}

/// Reads this PC's table; `None` when the firmware has none.
pub fn read() -> Option<Info> {
    const RSMB: FIRMWARE_TABLE_PROVIDER = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));
    // SAFETY: a size query.
    let n = unsafe { GetSystemFirmwareTable(RSMB, 0, None) } as usize;
    if n < 8 {
        return None;
    }
    let mut buf = vec![0u8; n];
    // SAFETY: the buffer and its length are passed together.
    let got = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut buf)) } as usize;
    if got < 8 || got > n {
        return None;
    }
    // RawSMBIOSData: calling method, major, minor, DMI revision, length, then the table.
    let len = le_u32(&buf, 4)? as usize;
    Some(parse((buf[1], buf[2]), buf.get(8..(8 + len).min(got))?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module() -> Vec<u8> {
        let mut s = vec![0u8; 0x28];
        s[0] = 17;
        s[1] = 0x28;
        s[8..10].copy_from_slice(&64u16.to_le_bytes());
        s[10..12].copy_from_slice(&64u16.to_le_bytes());
        s[0x0C..0x0E].copy_from_slice(&16384u16.to_le_bytes());
        s[0x0E] = 9;
        s[0x10] = 1;
        s[0x12] = 0x22;
        s[0x15..0x17].copy_from_slice(&6400u16.to_le_bytes());
        s[0x17] = 2;
        s[0x1A] = 3;
        s[0x1B] = 1;
        s[0x20..0x22].copy_from_slice(&6000u16.to_le_bytes());
        s[0x26..0x28].copy_from_slice(&1100u16.to_le_bytes());
        s.extend(b"DIMM 1\0Kingston\0KF564C32-16   \0\0");
        s
    }

    #[test]
    fn reads_a_memory_module() {
        let mut t = module();
        t.extend([127, 4, 0, 0, 0, 0]);
        let i = parse((3, 7), &t);
        let m = &i.modules[0];
        assert_eq!((m.size, m.kind, m.form), (16 << 30, "DDR5", "DIMM"));
        assert_eq!((m.speed, m.configured), (Some(6400), Some(6000)));
        assert_eq!(
            (m.maker.as_str(), m.part.as_str()),
            ("Kingston", "KF564C32-16")
        );
        assert_eq!((m.volts, m.ranks, m.ecc), (Some(1.1), Some(1), false));
    }

    #[test]
    fn two_structures_and_a_cut_one() {
        let mut t = module();
        t.extend(module());
        t.extend([17, 40, 0, 0]); // runs past the end
        assert_eq!(parse((3, 0), &t).modules.len(), 2);
        let mut cut = module();
        cut.truncate(50); // the strings stop without an end
        assert_eq!(parse((3, 0), &cut).modules.len(), 1);
    }

    #[test]
    fn reads_this_pc() {
        eprintln!("{:#?}", read());
    }

    /// Whatever the firmware says.
    #[test]
    fn damaged_tables_do_no_harm() {
        let whole = [module(), module(), vec![127, 4, 0, 0, 0, 0]].concat();
        crate::fuzz::feed(800, &[&whole], |b| {
            parse((3, 0), b);
        });
    }
}
