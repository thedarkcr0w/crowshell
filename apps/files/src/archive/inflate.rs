//! Reading what was packed with Deflate, as ZIP files have it.
//!
//! <https://www.rfc-editor.org/rfc/rfc1951>

use std::io::{Error, ErrorKind, Read, Result};

/// How far back a repeated piece can be.
pub const WINDOW: usize = 32 << 10;
/// What was unpacked is passed on in pieces of about this size.
const PIECE: usize = 256 << 10;

pub const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
pub const LEN_BITS: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
pub const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
pub const DIST_BITS: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order in which the lengths of the code for lengths come.
pub const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

fn damaged() -> Error {
    Error::new(ErrorKind::InvalidData, "The archive is damaged")
}

struct Bits<'a> {
    from: &'a mut dyn Read,
    buf: Vec<u8>,
    at: usize,
    len: usize,
    acc: u64,
    n: u32,
    /// Bits made up after the end.
    made_up: u32,
}

impl Bits<'_> {
    fn byte(&mut self) -> Result<Option<u8>> {
        if self.at == self.len {
            self.at = 0;
            self.len = loop {
                match self.from.read(&mut self.buf) {
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    r => break r?,
                }
            };
            if self.len == 0 {
                return Ok(None);
            }
        }
        self.at += 1;
        Ok(Some(self.buf[self.at - 1]))
    }

    /// At least `n` (up to 32) bits are there; zeros after the end, for a code that is looked
    /// up with more bits than it has.
    fn fill(&mut self, n: u32) -> Result<()> {
        while self.n < n {
            let b = match self.byte()? {
                Some(b) => b,
                None if self.made_up > 64 => return Err(damaged()),
                None => {
                    self.made_up += 8;
                    0
                }
            };
            self.acc |= u64::from(b) << self.n;
            self.n += 8;
        }
        Ok(())
    }

    fn take(&mut self, n: u32) -> Result<u32> {
        self.fill(n)?;
        let v = (self.acc & ((1 << n) - 1)) as u32;
        self.skip(n);
        Ok(v)
    }

    fn skip(&mut self, n: u32) {
        self.acc >>= n;
        self.n -= n;
    }
}

const FAST: u32 = 10;

/// A Huffman code.
struct Code {
    /// What the next [`FAST`] bits mean: symbol and length; 0 for longer ones.
    fast: Vec<u16>,
    count: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut count = [0u16; 16];
        for &l in lengths {
            count[usize::from(l)] += 1;
        }
        count[0] = 0;
        let mut left = 1i32;
        for c in &count[1..] {
            left = (left << 1) - i32::from(*c);
            if left < 0 {
                return Err(damaged());
            }
        }
        let mut next = [0u16; 16];
        for i in 1..15 {
            next[i + 1] = next[i] + count[i];
        }
        let mut symbols = vec![0u16; lengths.len()];
        // The first code of each length, for the table.
        let mut first = [0u32; 16];
        let mut code = 0u32;
        for i in 1..16 {
            code = (code + u32::from(count[i - 1])) << 1;
            first[i] = code;
        }
        let mut fast = vec![0u16; 1 << FAST];
        for (s, &l) in lengths.iter().enumerate() {
            let l = usize::from(l);
            if l == 0 {
                continue;
            }
            symbols[usize::from(next[l])] = s as u16;
            next[l] += 1;
            let c = first[l];
            first[l] += 1;
            if l as u32 <= FAST {
                let r = (c.reverse_bits() >> (32 - l)) as usize;
                for i in (r..1 << FAST).step_by(1 << l) {
                    fast[i] = (s as u16) << 4 | l as u16;
                }
            }
        }
        Ok(Self {
            fast,
            count,
            symbols,
        })
    }

    fn read(&self, b: &mut Bits<'_>) -> Result<usize> {
        b.fill(15)?;
        let f = self.fast[(b.acc & ((1 << FAST) - 1)) as usize];
        if f != 0 {
            b.skip(u32::from(f & 15));
            return Ok(usize::from(f >> 4));
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for l in 1..16 {
            code |= (b.acc >> (l - 1) & 1) as i32;
            let n = i32::from(self.count[l]);
            if code - n < first {
                b.skip(l as u32);
                return Ok(usize::from(self.symbols[(index + code - first) as usize]));
            }
            index += n;
            first = (first + n) << 1;
            code <<= 1;
        }
        Err(damaged())
    }
}

/// Unpacks all of `from`; `out` gets it in pieces. Says how much it was.
pub fn inflate(from: &mut dyn Read, out: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<u64> {
    Ok(inflate_some(from, out)?.0)
}

/// The same; also says how many bytes were read that are no part of it.
pub fn inflate_some(
    from: &mut dyn Read,
    out: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<(u64, usize)> {
    let mut b = Bits {
        from,
        buf: vec![0; 64 << 10],
        at: 0,
        len: 0,
        acc: 0,
        n: 0,
        made_up: 0,
    };
    // The window, and what comes after it; what is before `told` was passed on.
    let mut w: Vec<u8> = Vec::with_capacity(WINDOW + PIECE + 1024);
    let (mut told, mut total) = (0usize, 0u64);
    let mut pass = |w: &mut Vec<u8>, told: &mut usize, all: bool| -> Result<()> {
        if !all && w.len() < WINDOW + PIECE {
            return Ok(());
        }
        out(&w[*told..])?;
        total += (w.len() - *told) as u64;
        let keep = w.len().saturating_sub(WINDOW);
        w.drain(..keep);
        *told = w.len();
        Ok(())
    };
    let mut fixed: Option<(Code, Code)> = None;
    loop {
        let last = b.take(1)? == 1;
        match b.take(2)? {
            0 => {
                let odd = b.n % 8;
                b.skip(odd);
                let n = b.take(16)?;
                if b.take(16)? != n ^ 0xFFFF {
                    return Err(damaged());
                }
                for _ in 0..n {
                    let v = match b.n {
                        0 => b.byte()?.ok_or_else(damaged)?,
                        _ => b.take(8)? as u8,
                    };
                    w.push(v);
                }
                pass(&mut w, &mut told, false)?;
            }
            kind @ (1 | 2) => {
                let own;
                let (lit, dist) = if kind == 2 {
                    own = codes(&mut b)?;
                    (&own.0, &own.1)
                } else {
                    if fixed.is_none() {
                        let mut l = [8u8; 288];
                        l[144..256].fill(9);
                        l[256..280].fill(7);
                        fixed = Some((Code::new(&l)?, Code::new(&[5; 30])?));
                    }
                    let f = fixed.as_ref().ok_or_else(damaged)?;
                    (&f.0, &f.1)
                };
                loop {
                    match lit.read(&mut b)? {
                        s @ 0..256 => w.push(s as u8),
                        256 => break,
                        s @ 257..=285 => {
                            let s = s - 257;
                            let more = b.take(u32::from(LEN_BITS[s]))?;
                            let n = usize::from(LEN_BASE[s]) + more as usize;
                            let d = dist.read(&mut b)?;
                            if d >= DIST_BASE.len() {
                                return Err(damaged());
                            }
                            let more = b.take(u32::from(DIST_BITS[d]))?;
                            let d = usize::from(DIST_BASE[d]) + more as usize;
                            let from = w.len().checked_sub(d).ok_or_else(damaged)?;
                            if d >= n {
                                w.extend_from_within(from..from + n);
                            } else {
                                for i in from..from + n {
                                    let v = w[i];
                                    w.push(v);
                                }
                            }
                        }
                        _ => return Err(damaged()),
                    }
                    pass(&mut w, &mut told, false)?;
                }
            }
            _ => return Err(damaged()),
        }
        if b.made_up > b.n {
            return Err(damaged()); // it ended before
        }
        if last {
            break;
        }
    }
    pass(&mut w, &mut told, true)?;
    let left = b.len - b.at + ((b.n - b.made_up) / 8) as usize;
    Ok((total, left))
}

/// The codes of a block that brings its own.
fn codes(b: &mut Bits<'_>) -> Result<(Code, Code)> {
    let n_lit = b.take(5)? as usize + 257;
    let n_dist = b.take(5)? as usize + 1;
    let n_len = b.take(4)? as usize + 4;
    if n_lit > 286 || n_dist > 30 {
        return Err(damaged());
    }
    let mut l = [0u8; 19];
    for &i in &ORDER[..n_len] {
        l[i] = b.take(3)? as u8;
    }
    let code = Code::new(&l)?;
    let mut all = [0u8; 320];
    let mut i = 0;
    while i < n_lit + n_dist {
        let (v, n) = match code.read(b)? {
            s @ 0..16 => (s as u8, 1),
            16 if i == 0 => return Err(damaged()),
            16 => (all[i - 1], 3 + b.take(2)? as usize),
            17 => (0, 3 + b.take(3)? as usize),
            _ => (0, 11 + b.take(7)? as usize),
        };
        if i + n > n_lit + n_dist {
            return Err(damaged());
        }
        all[i..i + n].fill(v);
        i += n;
    }
    Ok((
        Code::new(&all[..n_lit])?,
        Code::new(&all[n_lit..n_lit + n_dist])?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(packed: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        inflate(&mut &packed[..], &mut |p| {
            out.extend_from_slice(p);
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn unpacks_what_others_packed() {
        // Stored; and zlib's, with the fixed codes.
        assert_eq!(
            all(&[1, 3, 0, 0xFC, 0xFF, b'a', b'b', b'c']).unwrap(),
            b"abc"
        );
        let fixed = [
            0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x27, 0xb9, 0x00,
        ];
        assert_eq!(all(&fixed).unwrap(), b"hello hello hello hello\n");
    }

    #[test]
    fn damage_is_an_error_and_never_a_panic() {
        for seed in 0..4000u32 {
            let mut x = seed.wrapping_mul(2_654_435_761) | 1;
            let junk: Vec<u8> = (0..60)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            let _ = all(&junk);
        }
        assert!(all(&[]).is_err());
        assert!(all(&[0xCB, 0x48]).is_err());
    }
}
