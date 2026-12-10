//! The profiles a Logitech mouse keeps in its own memory (HID++ feature 0x8100): which there
//! are, which is in use, and what is in one.
//!
//! The memory is sectors with a checksum at the end; sector 0 lists the profiles. Where things
//! are in a profile depends on its format. Formats 6 to 8, which the newer mice have (8: the
//! SUPERSTRIKE), are known well enough here to change something; their layout was worked out by
//! <https://github.com/libratbag/libratbag/pull/1896>,
//! <https://github.com/Adhamura/superstrike-studio> and
//! <https://github.com/mclol0/linux-superstrike> (all MIT), and a profile that doesn't look
//! like that ([`Profile::read`]) is left alone. Changing one keeps every byte that is not
//! meant, makes a copy of the profile as it was first, and reads back what was written.

use std::path::PathBuf;

use crow_win32::hidio::refused;

use crate::hidpp::{Answer, Talk, Trouble};

pub const FEATURE: u16 = 0x8100;

/// The mouse goes by its own memory, or by what the PC tells it.
pub const MODE_OWN: u8 = 1;
pub const MODE_PC: u8 = 2;

/// Sectors from here on are the factory's and can't be written.
const ROM: u16 = 0x0100;
/// The formats we know; from the second on they have a filter for the wheel, the third has
/// what the analog buttons do.
const FORMATS: [u8; 3] = [6, 7, 8];
const SIZE: usize = 255;

// Where things are in a profile of these formats.
pub const RATE_WIRELESS: usize = 0x00;
pub const RATE_CABLE: usize = 0x01;
pub const STAGE_FIRST: usize = 0x02;
const STAGES: usize = 0x04;
const FILTER: usize = 0x25;
const HITS: usize = 0x26;
const DIM: usize = 0x2C;
const SLEEP: usize = 0x2E;
const BUTTONS: usize = 0x30;
const NAME: usize = 0xA0;
const NAME_CHARS: usize = 24;

pub const STAGE_COUNT: usize = 5;
/// Buttons people can press; the memory has room for more.
pub const BUTTON_COUNT: usize = 5;

/// CRC-16/CCITT, starting with ones.
pub fn checksum(data: &[u8]) -> u16 {
    data.iter().fold(0xFFFF, |crc, b| {
        (0..8).fold(crc ^ u16::from(*b) << 8, |c, _| match c & 0x8000 {
            0 => c << 1,
            _ => c << 1 ^ 0x1021,
        })
    })
}

fn sound(sector: &[u8]) -> bool {
    let Some((data, crc)) = sector.split_last_chunk::<2>() else {
        return false;
    };
    checksum(data) == u16::from_be_bytes(*crc)
}

/// What a mouse says about its memory.
#[derive(Clone, Copy, Debug)]
pub struct Memory {
    pub format: u8,
    pub profiles: u8,
    pub size: u16,
}

pub fn memory(t: &mut Talk) -> Answer<Memory> {
    let a = t.call(FEATURE, 0, &[])?;
    Ok(Memory {
        format: a[1],
        profiles: a[3],
        size: u16::from_be_bytes([a[7], a[8]]),
    })
}

pub fn mode(t: &mut Talk) -> Answer<u8> {
    Ok(t.call(FEATURE, 2, &[])?[0])
}

pub fn set_mode(t: &mut Talk, mode: u8) -> Answer<()> {
    t.call(FEATURE, 1, &[mode]).map(|_| ())
}

/// The sector of the profile in use; 0 when there is none.
pub fn current(t: &mut Talk) -> Answer<u16> {
    let a = t.call(FEATURE, 4, &[])?;
    Ok(u16::from_be_bytes([a[0], a[1]]))
}

pub fn set_current(t: &mut Talk, sector: u16) -> Answer<()> {
    t.call(FEATURE, 3, &sector.to_be_bytes()).map(|_| ())
}

/// Which of the profile's DPI stages is in use.
pub fn stage(t: &mut Talk) -> Answer<u8> {
    Ok(t.call(FEATURE, 11, &[])?[0])
}

pub fn set_stage(t: &mut Talk, stage: u8) -> Answer<()> {
    t.call(FEATURE, 12, &[stage]).map(|_| ())
}

/// `len` bytes of a sector from `at`. Reading past the end of one is refused, so the last
/// piece starts earlier.
fn read_part(t: &mut Talk, sector: u16, size: usize, at: usize, len: usize) -> Answer<Vec<u8>> {
    let mut out = Vec::new();
    while out.len() < len {
        let want = at + out.len();
        let from = want.min(size.saturating_sub(16));
        let [a, b] = sector.to_be_bytes();
        let [c, d] = (from as u16).to_be_bytes();
        let got = t.call(FEATURE, 5, &[a, b, c, d])?;
        let part = got.get(want - from..16).unwrap_or_default();
        if part.is_empty() {
            return Err(Trouble::No(2));
        }
        out.extend_from_slice(part);
    }
    out.truncate(len);
    Ok(out)
}

/// A whole sector, its checksum looked at; `None` when that is wrong three times.
fn read_sector(t: &mut Talk, sector: u16, size: usize) -> Answer<Option<Vec<u8>>> {
    for _ in 0..3 {
        let s = read_part(t, sector, size, 0, size)?;
        if sound(&s) {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

/// The profiles that can be used: sector, and the name it has or a number.
pub fn list(t: &mut Talk, m: &Memory) -> Answer<Vec<(u16, String)>> {
    let size = m.size as usize;
    if size < 64 {
        return Ok(Vec::new());
    }
    let table = read_part(t, 0, size, 0, (usize::from(m.profiles) * 4).min(size))?;
    let mut out = Vec::new();
    for (sector, n) in entries(&table) {
        // The name is in the same place in all formats.
        let name = match size >= NAME + 2 * NAME_CHARS {
            true => name_in(&read_part(t, sector, size, NAME, 2 * NAME_CHARS)?),
            false => String::new(),
        };
        out.push((
            sector,
            match name.is_empty() {
                true => format!("Profile {n}"),
                false => name,
            },
        ));
    }
    Ok(out)
}

/// The profiles in the table of sector 0 that are turned on: sector and number (pure; unit
/// tested).
fn entries(table: &[u8]) -> Vec<(u16, usize)> {
    table
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .take_while(|(_, e)| e[..2] != [0xFF, 0xFF])
        .filter(|(_, e)| e[2] == 1 && e[..2] != [0, 0])
        .map(|(i, e)| (u16::from_be_bytes([e[0], e[1]]), i + 1))
        .collect()
}

fn name_in(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|u| *u != 0 && *u != 0xFFFF)
        .collect();
    String::from_utf16_lossy(&units).trim().to_string()
}

/// The PC sets the mouse up no more, its own memory does: only where there is a profile in it.
/// Without one, some mice are left with buttons that do nothing.
pub fn use_own(t: &mut Talk) -> Answer<()> {
    let m = memory(t)?;
    let table = match m.size {
        64.. => read_sector(t, 0, m.size as usize)?,
        _ => None,
    };
    match table.is_some_and(|t| !entries(&t).is_empty()) {
        true => set_mode(t, MODE_OWN),
        false => Err(Trouble::Broken(refused(
            "there is no profile in the mouse's memory; G HUB can put one there",
        ))),
    }
}

/// A profile in one of the [`FORMATS`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub format: u8,
    pub sector: u16,
    pub bytes: Vec<u8>,
}

/// Where a mouse takes its DPI from in one of five steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    /// 0: it is off.
    pub x: u16,
    pub y: u16,
    /// 1 low, 2 medium, 3 high.
    pub lift: u8,
}

/// How one of the two big buttons of a SUPERSTRIKE clicks, in the mouse's own numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hits {
    pub actuation: u8,
    pub rapid: u8,
    pub rapid_on: bool,
    pub haptics: u8,
}

impl Hits {
    /// The three bytes it is in the mouse, where the numbers are in the upper six bits.
    pub fn parse(b: &[u8]) -> Self {
        Self {
            actuation: b[0] >> 2,
            rapid: b[1] >> 2,
            rapid_on: b[1] & 1 != 0,
            haptics: b[2] >> 2,
        }
    }

    /// `was` are the bytes as they were, whose other bits stay.
    pub fn bytes(self, was: [u8; 3]) -> [u8; 3] {
        [
            self.actuation << 2 | was[0] & 3,
            self.rapid << 2 | was[1] & 2 | u8::from(self.rapid_on),
            self.haptics << 2 | was[2] & 3,
        ]
    }
}

impl Profile {
    /// The profile in use, if it is of the kind we know and nothing in it looks odd. `Err` with
    /// why not, in words.
    pub fn read(t: &mut Talk, m: &Memory) -> Answer<Result<Self, &'static str>> {
        let sector = current(t)?;
        if !FORMATS.contains(&m.format) || m.size as usize != SIZE {
            return Ok(Err(
                "The profile is in a form CrowShell doesn't know; it isn't touched.",
            ));
        }
        if sector == 0 || sector >= ROM {
            return Ok(Err(
                "The mouse uses the profile it came with, which can't be changed.",
            ));
        }
        let p = match read_sector(t, sector, SIZE)? {
            Some(bytes) => Self {
                format: m.format,
                sector,
                bytes,
            },
            None => return Ok(Err("The profile can't be read without errors.")),
        };
        Ok(match p.makes_sense() {
            true => Ok(p),
            false => Err("The profile isn't what CrowShell expects; it isn't touched."),
        })
    }

    /// Everything we know is something that can be.
    pub fn makes_sense(&self) -> bool {
        let b = &self.bytes;
        if b.len() != SIZE || !sound(b) {
            return false;
        }
        let first = b[STAGE_FIRST] as usize;
        let stage = |i| self.stage(i);
        let dpi = |v: u16| (50..=60_000).contains(&v);
        let stages = (0..STAGE_COUNT).map(stage).filter(|s| s.x != 0);
        let buttons = (0..BUTTON_COUNT).map(|i| self.button(i));
        b[RATE_WIRELESS] <= 6
            && b[RATE_CABLE] <= 6
            && first < STAGE_COUNT
            && dpi(stage(first).x)
            && stages.clone().all(|s| dpi(s.x) && dpi(s.y) && s.lift <= 3)
            && buttons
                .clone()
                .all(|a| matches!(a[0] >> 4, 0x8 | 0x9) || a == NOT_SET)
            && buttons.clone().any(|a| a == LEFT_CLICK)
    }

    pub fn stage(&self, i: usize) -> Stage {
        let b = &self.bytes[STAGES + 5 * i..];
        Stage {
            x: u16::from_le_bytes([b[0], b[1]]),
            y: u16::from_le_bytes([b[2], b[3]]),
            lift: b[4],
        }
    }

    /// Sets a stage's DPI, 0 for off; left to right and up and down alike.
    pub fn set_stage(&mut self, i: usize, dpi: u16) {
        let b = &mut self.bytes[STAGES + 5 * i..];
        let d = dpi.to_le_bytes();
        b[..4].copy_from_slice(&[d[0], d[1], d[0], d[1]]);
        // A stage that was off has no lift-off distance; medium.
        if dpi != 0 && !(1..=3).contains(&b[4]) {
            b[4] = 2;
        }
    }

    pub fn set_lift(&mut self, lift: u8) {
        for i in 0..STAGE_COUNT {
            if self.stage(i).x != 0 {
                self.bytes[STAGES + 5 * i + 4] = lift;
            }
        }
    }

    /// Whether it says how the analog buttons click.
    pub fn has_hits(&self) -> bool {
        self.format >= 8
    }

    /// Tenths of a second in which the wheel has to be turned a second time to count; `None`
    /// where there is no such thing. Games that jump by the wheel are what it is for.
    pub fn filter(&self) -> Option<u8> {
        (self.format >= 7).then(|| match self.bytes[FILTER] {
            v @ 10..=100 => v / 10,
            _ => 0,
        })
    }

    pub fn set_filter(&mut self, tenths: u8) {
        self.bytes[FILTER] = tenths.min(10) * 10;
    }

    pub fn hits(&self, button: usize) -> Hits {
        Hits::parse(&self.bytes[HITS + 3 * button..])
    }

    pub fn set_hits(&mut self, button: usize, h: Hits) {
        let b = &mut self.bytes[HITS + 3 * button..];
        let n = h.bytes([b[0], b[1], b[2]]);
        b[..3].copy_from_slice(&n);
    }

    pub fn button(&self, i: usize) -> [u8; 4] {
        let b = &self.bytes[BUTTONS + 4 * i..];
        [b[0], b[1], b[2], b[3]]
    }

    pub fn set_button(&mut self, i: usize, a: [u8; 4]) {
        self.bytes[BUTTONS + 4 * i..][..4].copy_from_slice(&a);
    }

    /// Seconds until it saves power, and until it sleeps.
    pub fn times(&self) -> (u16, u16) {
        let at = |i| u16::from_le_bytes([self.bytes[i], self.bytes[i + 1]]);
        (at(DIM), at(SLEEP))
    }

    pub fn set_sleep(&mut self, seconds: u16) {
        self.bytes[SLEEP..][..2].copy_from_slice(&seconds.to_le_bytes());
    }

    /// Where the profile is kept as it was before we first changed it. `unit` is the mouse's.
    fn copy_file(unit: &str, sector: u16) -> Option<PathBuf> {
        Some(copies()?.join(format!("{unit}-{sector:04x}.profile")))
    }

    /// The profile as it was before we first changed it, if we did.
    pub fn copy(&self, unit: &str) -> Option<Self> {
        let bytes = std::fs::read(Self::copy_file(unit, self.sector)?).ok()?;
        let p = Self {
            format: self.format,
            sector: self.sector,
            bytes,
        };
        (p.makes_sense() && p.bytes != self.bytes).then_some(p)
    }

    /// Writes it to the mouse, where it takes the place of `was`, and has the mouse use it.
    pub fn write(mut self, t: &mut Talk, was: &Self, unit: &str) -> Answer<()> {
        if self.sector != was.sector {
            return Err(Trouble::No(2));
        }
        let at = SIZE - 2;
        let crc = checksum(&self.bytes[..at]).to_be_bytes();
        self.bytes[at..].copy_from_slice(&crc);
        if self.bytes == was.bytes {
            return Ok(());
        }
        if !self.makes_sense() {
            return Err(Trouble::No(2));
        }
        save_copy(unit, was)?;
        let stage = stage(t).ok();
        write_sector(t, self.sector, &self.bytes)?;
        if read_sector(t, self.sector, SIZE)?.as_ref() != Some(&self.bytes) {
            return Err(Trouble::Broken(refused(
                "the mouse didn't keep it; nothing was lost, try again",
            )));
        }
        // Chosen again, it is read again; the DPI stays the one in use.
        set_current(t, self.sector)?;
        if let Some(s) = stage {
            let _ = set_stage(t, s);
        }
        Ok(())
    }
}

/// The folder of the copies.
fn copies() -> Option<PathBuf> {
    #[cfg(test)]
    return Some(tests::folder());
    #[cfg(not(test))]
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("CrowShell")
            .join("mice"),
    )
}

/// Keeps a copy of a profile as it was, once.
fn save_copy(unit: &str, p: &Profile) -> Answer<()> {
    let cannot = |e: std::io::Error| {
        Trouble::Broken(refused(&format!(
            "a copy of the mouse's profile can't be saved first: {e}"
        )))
    };
    let Some(file) = Profile::copy_file(unit, p.sector) else {
        return Ok(());
    };
    if !file.exists() {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(cannot)?;
        }
        std::fs::write(&file, &p.bytes).map_err(cannot)?;
    }
    Ok(())
}

fn write_sector(t: &mut Talk, sector: u16, bytes: &[u8]) -> Answer<()> {
    let [a, b] = sector.to_be_bytes();
    let [c, d] = (bytes.len() as u16).to_be_bytes();
    // The memory is slow: an answer that is late is no reason to stop in the middle. What was
    // written is read back afterwards.
    let mut step = |function: u8, with: &[u8]| match t.call(FEATURE, function, with) {
        Err(Trouble::Off) => Ok(()),
        r => r.map(|_| ()),
    };
    step(6, &[a, b, 0, 0, c, d])?;
    for part in bytes.chunks(16) {
        step(7, part)?;
    }
    step(8, &[])
}

// --- What a button does ----------------------------------------------------------------------

pub const LEFT_CLICK: [u8; 4] = [0x80, 1, 0, 1];
/// As the mouse came.
pub const NOT_SET: [u8; 4] = [0xFF; 4];

const CTRL: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;
const WIN: u8 = 8;

/// What a button can be set to: what is in the mouse's memory for it, and what people call it.
pub fn actions() -> Vec<([u8; 4], String)> {
    let mut v: Vec<([u8; 4], String)> = Vec::new();
    let click = |mask: u16| [0x80, 1, (mask >> 8) as u8, mask as u8];
    for (mask, name) in [
        (0x01, "Left click"),
        (0x02, "Right click"),
        (0x04, "Middle click"),
        (0x08, "Back"),
        (0x10, "Forward"),
    ] {
        v.push((click(mask), name.into()));
    }
    for (f, name) in [
        (0x03, "Next DPI stage"),
        (0x04, "Previous DPI stage"),
        (0x05, "DPI stages in turn"),
        (0x06, "The first DPI stage"),
        (0x08, "Next profile"),
        (0x09, "Previous profile"),
        (0x0A, "Profiles in turn"),
        (0x11, "Scroll up"),
        (0x10, "Scroll down"),
    ] {
        v.push(([0x90, f, 0xFF, 0], name.into()));
    }
    v.push(([0x80, 0, 0xFF, 0xFF], "Nothing".into()));
    // Usages of the consumer page, <https://usb.org/sites/default/files/hut1_4.pdf>.
    for (u, name) in [
        (0xCD_u16, "Play or pause"),
        (0xB5, "Next song"),
        (0xB6, "Previous song"),
        (0xE2, "Mute"),
        (0xE9, "Louder"),
        (0xEA, "Quieter"),
    ] {
        v.push(([0x80, 3, (u >> 8) as u8, u as u8], name.into()));
    }
    let mut key = |modifiers: u8, usage: u8, name: String| {
        v.push(([0x80, 2, modifiers, usage], name));
    };
    for (modifiers, usage, name) in [
        (CTRL, 0x06, "Copy (Ctrl+C)"),
        (CTRL, 0x19, "Paste (Ctrl+V)"),
        (CTRL, 0x1B, "Cut (Ctrl+X)"),
        (CTRL, 0x1D, "Undo (Ctrl+Z)"),
        (CTRL, 0x1C, "Redo (Ctrl+Y)"),
        (CTRL, 0x17, "New tab (Ctrl+T)"),
        (CTRL, 0x1A, "Close the tab (Ctrl+W)"),
        (ALT, 0x3D, "Close the window (Alt+F4)"),
        (WIN, 0x2B, "Task View (Win+Tab)"),
        (WIN, 0x07, "Show the desktop (Win+D)"),
        (WIN | SHIFT, 0x16, "Screenshot (Win+Shift+S)"),
    ] {
        key(modifiers, usage, name.into());
    }
    for (usage, name) in [
        (0x28, "Enter"),
        (0x29, "Esc"),
        (0x2A, "Backspace"),
        (0x2B, "Tab"),
        (0x2C, "Space"),
        (0x39, "Caps Lock"),
        (0x46, "Print Screen"),
        (0x49, "Insert"),
        (0x4A, "Home"),
        (0x4B, "Page Up"),
        (0x4C, "Delete"),
        (0x4D, "End"),
        (0x4E, "Page Down"),
        (0x4F, "Right arrow"),
        (0x50, "Left arrow"),
        (0x51, "Down arrow"),
        (0x52, "Up arrow"),
        (0xE0, "Ctrl"),
        (0xE1, "Shift"),
        (0xE2, "Alt"),
    ] {
        key(0, usage, name.into());
    }
    for i in 0..12 {
        key(0, 0x3A + i, format!("F{}", i + 1));
    }
    for i in 0..12 {
        key(0, 0x68 + i, format!("F{}", i + 13));
    }
    for i in 0..26u8 {
        key(0, 0x04 + i, char::from(b'A' + i).to_string());
    }
    for i in 0..10u8 {
        key(0, 0x1E + i, ((i + 1) % 10).to_string());
    }
    v
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Copies made in tests don't go where the user's are; each test has its own.
    pub fn folder() -> PathBuf {
        let name = format!(
            "crowshell-mice-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        std::env::temp_dir().join(name)
    }

    /// A profile as a SUPERSTRIKE has it.
    pub fn sample() -> Profile {
        let mut b = vec![0xFF; SIZE];
        b[RATE_WIRELESS] = 6;
        b[RATE_CABLE] = 3;
        b[STAGE_FIRST] = 1;
        b[3] = 0;
        for (i, dpi) in [800u16, 1600, 3200, 0, 0].into_iter().enumerate() {
            let d = dpi.to_le_bytes();
            b[STAGES + 5 * i..][..5].copy_from_slice(&[d[0], d[1], d[0], d[1], 2]);
        }
        b[HITS..][..6].copy_from_slice(&[5 << 2, 2 << 2 | 1, 3 << 2, 4 << 2, 5 << 2, 0]);
        b[DIM..][..4].copy_from_slice(&[60, 0, 44, 1]);
        for (i, mask) in [1, 2, 4, 8, 16].into_iter().enumerate() {
            b[BUTTONS + 4 * i..][..4].copy_from_slice(&[0x80, 1, 0, mask]);
        }
        for (i, c) in "Games\0".encode_utf16().enumerate() {
            b[NAME + 2 * i..][..2].copy_from_slice(&c.to_le_bytes());
        }
        let crc = checksum(&b[..SIZE - 2]).to_be_bytes();
        b[SIZE - 2..].copy_from_slice(&crc);
        Profile {
            format: 8,
            sector: 1,
            bytes: b,
        }
    }

    #[test]
    fn checksums() {
        // The well-known check value of CRC-16/CCITT-FALSE.
        assert_eq!(checksum(b"123456789"), 0x29B1);
    }

    #[test]
    fn reads_a_profile() {
        let p = sample();
        assert!(p.makes_sense());
        let s = p.stage(1);
        assert_eq!((s.x, s.y, s.lift), (1600, 1600, 2));
        let l = p.hits(0);
        assert_eq!(
            (l.actuation, l.rapid, l.rapid_on, l.haptics),
            (5, 2, true, 3)
        );
        assert!(!p.hits(1).rapid_on);
        assert_eq!(p.times(), (60, 300));
        assert_eq!(name_in(&p.bytes[NAME..NAME + 48]), "Games");
    }

    #[test]
    fn odd_profiles_are_left_alone() {
        let wrong = |change: fn(&mut Vec<u8>)| {
            let mut p = sample();
            change(&mut p.bytes);
            let crc = checksum(&p.bytes[..SIZE - 2]).to_be_bytes();
            p.bytes[SIZE - 2..].copy_from_slice(&crc);
            assert!(!p.makes_sense());
        };
        wrong(|b| b[RATE_WIRELESS] = 9);
        wrong(|b| b[STAGE_FIRST] = 4); // a stage that is off
        wrong(|b| b[BUTTONS] = 0x20);
        wrong(|b| b[BUTTONS + 3] = 2); // no left click left
        let mut p = sample();
        p.bytes[0x90] ^= 1; // the checksum
        assert!(!p.makes_sense());
    }

    #[test]
    fn changes_only_what_is_meant() {
        let was = sample();
        let mut p = was.clone();
        let h = p.hits(0);
        p.set_hits(
            0,
            Hits {
                actuation: 7,
                rapid_on: false,
                ..h
            },
        );
        p.set_stage(3, 6450);
        p.set_button(4, [0x90, 5, 0xFF, 0]);
        let changed: Vec<usize> = (0..SIZE).filter(|&i| p.bytes[i] != was.bytes[i]).collect();
        let stage = STAGES + 15;
        let button = BUTTONS + 16;
        assert_eq!(
            changed,
            [
                stage,
                stage + 1,
                stage + 2,
                stage + 3,
                HITS,
                HITS + 1,
                button,
                button + 1,
                button + 2,
                button + 3
            ]
        );
        assert_eq!(p.bytes[HITS..HITS + 2], [7 << 2, 2 << 2]);
    }

    #[test]
    fn profile_table() {
        let t = [
            0, 1, 1, 0xFF, 0, 2, 0, 0xFF, 0, 3, 1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 5, 1, 0,
        ];
        assert_eq!(entries(&t), [(1, 1), (3, 3)]);
    }

    #[test]
    fn actions_are_told_apart() {
        let all = actions();
        for (i, a) in all.iter().enumerate() {
            assert!(!all[..i].iter().any(|b| b.0 == a.0 || b.1 == a.1), "{a:?}");
        }
        assert_eq!(all[0].0, LEFT_CLICK);
    }
}
