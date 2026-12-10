//! The packets MCHOSE's magnetic keyboards understand, as their web driver sends them.
//!
//! A request is an output report of 64 bytes: `55`, the command, 0, a checksum (the sum of all
//! that follows it), how many bytes it is about (56 at most), where they begin in the area the
//! command is for (two bytes, the low one first), 0, and the bytes themselves where something
//! is written. The answer starts with `AA` and the same command, length and place. In between
//! come reports nobody asked for (a key changed the profile, a light went on), which start
//! with other numbers and are passed over.
//!
//! Only commands the web driver itself uses for reading and for writing settings are here.
//! Those for the firmware, calibration and tests are left out on purpose.

use std::time::{Duration, Instant};

use crow_win32::hidio;

use crate::{Result, refused};

/// What can be read: none of these changes anything on the keyboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Get {
    /// Firmware version.
    Info = 3,
    /// Which profile is on, how many there are, and their order.
    Base = 4,
    /// 64 bytes for each profile: polling rate, lights, modes.
    Config = 5,
    /// What the keys did when they left the factory: 3 bytes a key, 512 a layer, 4 layers a
    /// profile.
    Factory = 7,
    /// What the keys do, laid out as `Factory`.
    Keys = 8,
    /// The keys' own colors: 3 bytes a key, 512 a profile.
    Colors = 10,
    /// How deep the keys are pressed: 8 bytes a key, 1024 a profile.
    Travel = 160,
    /// Keys that do up to four things on the way down and up: 24 bytes each, 768 a profile.
    Dynamic = 162,
    /// Pairs of keys (tap and hold, snap tap): 6 bytes each, 256 a profile.
    Pairs = 164,
    /// Keys that stay on until they are pressed again: 3 bytes each, 128 a profile.
    Toggles = 166,
}

/// What can be written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Put {
    Base = 14,
    Config = 6,
    Keys = 9,
    Colors = 11,
    Travel = 161,
    Dynamic = 163,
    Pairs = 165,
    Toggles = 167,
    /// A profile as it left the factory (its number), or all of them (255).
    Reset = 238,
}

/// The most bytes a packet can be about.
pub const MOST: usize = 56;
const PACKET: usize = 64;
const ASK: u8 = 0x55;
const ANSWER: u8 = 0xAA;
/// How long to wait for an answer, and how often to ask. The web driver waits a second, three
/// times; answers come within a few milliseconds.
const PATIENCE: Duration = Duration::from_millis(400);
const TRIES: usize = 3;

/// What packets go through: the keyboard, or a made-up one in tests.
pub trait Wire {
    /// Sends an output report, its id (0) first.
    fn write(&mut self, report: &[u8]) -> Result<()>;
    /// The next input report, its id first; `None` when none comes in time.
    fn read(&mut self, time: Duration) -> Result<Option<Vec<u8>>>;
}

impl Wire for hidio::Channel {
    fn write(&mut self, report: &[u8]) -> Result<()> {
        hidio::Channel::write(self, report)
    }

    fn read(&mut self, time: Duration) -> Result<Option<Vec<u8>>> {
        hidio::Channel::read(self, time)
    }
}

/// A packet, with the report id (0) before it. Without `data` it asks for `len` bytes.
pub fn packet(command: u8, offset: u16, len: usize, data: &[u8]) -> Vec<u8> {
    debug_assert!(len <= MOST && (data.is_empty() || data.len() == len));
    let [lo, hi] = offset.to_le_bytes();
    let sum = data
        .iter()
        .fold((len as u8).wrapping_add(lo).wrapping_add(hi), |s, b| {
            s.wrapping_add(*b)
        });
    let mut p = vec![0, ASK, command, 0, sum, len as u8, lo, hi, 0];
    p.extend_from_slice(data);
    p.resize(1 + PACKET, 0);
    p
}

/// The bytes of an answer to `asked`, if `report` is one.
pub fn answer<'a>(asked: &[u8], report: &'a [u8]) -> Option<&'a [u8]> {
    let len = asked[5];
    let ours = report.len() > 9
        && report[1] == ANSWER
        && report[2] == asked[2]
        && report[5] <= len
        && report[6..8] == asked[6..8];
    ours.then(|| report.get(9..9 + len as usize)).flatten()
}

/// The windows of 56 bytes that have to be written so that `before` becomes `after`. Things of
/// `unit` bytes (a key's) are never split between two windows, and every window is full, as
/// the web driver's are: the keyboard is not asked to write less.
pub fn windows(before: &[u8], after: &[u8], unit: usize) -> Vec<std::ops::Range<usize>> {
    let len = before.len().min(after.len());
    let size = MOST.min(len);
    let mut found: Vec<std::ops::Range<usize>> = Vec::new();
    for at in (0..len).filter(|&i| before[i] != after[i]) {
        let first = at / unit * unit;
        let inside = |r: &std::ops::Range<usize>| {
            r.contains(&first) && r.contains(&(first + unit - 1).min(len - 1))
        };
        if !found.last().is_some_and(inside) {
            let start = first.min(len - size);
            found.push(start..start + size);
        }
    }
    found
}

/// A conversation with a keyboard, and how often it asks when there is no answer.
pub struct Link<W>(pub W, usize);

impl<W: Wire> Link<W> {
    pub fn new(wire: W) -> Self {
        Self(wire, TRIES)
    }

    /// Asks only once.
    pub fn impatient(mut self) -> Self {
        self.1 = 1;
        self
    }

    fn talk(&mut self, packet: &[u8]) -> Result<Vec<u8>> {
        for _ in 0..self.1 {
            self.0.write(packet)?;
            let end = Instant::now() + PATIENCE;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                let Some(report) = self.0.read(left)? else {
                    break;
                };
                if let Some(data) = answer(packet, &report) {
                    return Ok(data.to_vec());
                }
            }
        }
        Err(refused("the keyboard doesn't answer"))
    }

    /// Reads `len` bytes from `offset` on.
    pub fn get(&mut self, what: Get, offset: usize, len: usize) -> Result<Vec<u8>> {
        let mut all = Vec::with_capacity(len);
        while all.len() < len {
            let n = (len - all.len()).min(MOST);
            let p = packet(what as u8, (offset + all.len()) as u16, n, &[]);
            all.extend(self.talk(&p)?);
        }
        Ok(all)
    }

    /// Writes 56 bytes or fewer at `offset`.
    pub fn put(&mut self, what: Put, offset: usize, data: &[u8]) -> Result<()> {
        let p = packet(what as u8, offset as u16, data.len(), data);
        self.talk(&p).map(|_| ())
    }

    /// Writes without waiting for an answer.
    pub fn send(&mut self, what: Put, offset: usize, data: &[u8]) -> Result<()> {
        let p = packet(what as u8, offset as u16, data.len(), data);
        self.0.write(&p)
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn packets_as_the_web_driver_makes_them() {
        // Its `getInfo`: 56 bytes of command 3 from 0 on.
        let p = packet(3, 0, 56, &[]);
        assert_eq!(p.len(), 65);
        assert_eq!(p[..10], [0, 0x55, 3, 0, 56, 56, 0, 0, 0, 0]);
        // `getFuncConfig` of profile 2 (64 bytes a profile), its last 8 bytes.
        let p = packet(5, 2 * 64 + 56, 8, &[]);
        assert_eq!(p[1..9], [0x55, 5, 0, 8 + 184, 8, 184, 0, 0]);
        // A key's bytes in layer 1 of profile 1: 512 * 5 + 3 * 10 = 0x0A1E.
        let p = packet(9, 0x0A1E, 3, &[16, 0, 41]);
        assert_eq!(
            p[1..12],
            [
                0x55,
                9,
                0,
                3 + 0x1E + 0x0A + 57,
                3,
                0x1E,
                0x0A,
                0,
                16,
                0,
                41
            ]
        );
        // The sum runs over.
        let p = packet(161, 0x03FF, 2, &[200, 100]);
        assert_eq!(p[4], ((2 + 0xFF + 3 + 300) & 0xFF) as u8);
    }

    #[test]
    fn answers_are_told_apart() {
        let asked = packet(160, 1024, 8, &[]);
        let mut a = asked.clone();
        a[1] = 0xAA;
        a[9..17].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(answer(&asked, &a), Some(&[1, 2, 3, 4, 5, 6, 7, 8][..]));
        for (at, wrong) in [(1, 0xA1), (2, 161), (5, 56), (6, 8), (7, 0)] {
            let mut b = a.clone();
            b[at] = wrong;
            assert_eq!(answer(&asked, &b), None, "byte {at}");
        }
        assert_eq!(answer(&asked, &a[..12]), None);
    }

    #[test]
    fn only_what_changed_is_written() {
        let before = vec![0u8; 384];
        let mut after = before.clone();
        assert!(windows(&before, &after, 3).is_empty());
        after[7] = 1;
        assert_eq!(windows(&before, &after, 3), [6..62]);
        // A key that lies across the end of a window begins another one.
        after[60] = 1;
        after[62] = 1;
        assert_eq!(windows(&before, &after, 3), [6..62, 60..116]);
        // At the end: a whole window, moved back.
        let mut after = before.clone();
        after[383] = 1;
        assert_eq!(windows(&before, &after, 3), [328..384]);
        // All of it: every byte once or more.
        let w = windows(&before, &[1; 384], 3);
        assert!((0..384).all(|i| w.iter().any(|r| r.contains(&i))));
    }
}
