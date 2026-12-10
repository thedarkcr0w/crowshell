//! Packing with Deflate, as ZIP files have it.
//!
//! <https://www.rfc-editor.org/rfc/rfc1951>

use super::inflate::{DIST_BASE, DIST_BITS, LEN_BASE, LEN_BITS, ORDER, WINDOW};

/// How many places with the same beginning are compared, and from which length on a match is
/// good enough.
const TRIES: usize = 40;
const GOOD: usize = 96;
const LONGEST: usize = 258;
/// How much is described by one code.
const BLOCK: usize = 1 << 15;
const NONE: u32 = u32::MAX;

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, n: u32) {
        self.acc |= u64::from(v) << self.n;
        self.n += n;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    /// To the next whole byte.
    fn align(&mut self) {
        if self.n > 0 {
            self.put(0, 8 - self.n);
        }
    }
}

/// How long the codes are for things that occur so often, none longer than `max`.
fn lengths(freq: &[u32], max: usize) -> Vec<u8> {
    let mut out = vec![0u8; freq.len()];
    let mut by: Vec<(u32, usize)> = freq
        .iter()
        .enumerate()
        .filter(|(_, f)| **f > 0)
        .map(|(s, f)| (*f, s))
        .collect();
    by.sort_unstable();
    let n = by.len();
    if n < 2 {
        if let Some((_, s)) = by.first() {
            out[*s] = 1;
        }
        return out;
    }
    // The tree: the two rarest become one, again and again.
    let mut weight: Vec<u64> = by.iter().map(|b| u64::from(b.0)).collect();
    let mut parent = vec![0usize; 2 * n - 1];
    let (mut leaf, mut node) = (0, n);
    for made in n..2 * n - 1 {
        let mut both = 0;
        for _ in 0..2 {
            let take_leaf = leaf < n && (node >= made || weight[leaf] <= weight[node]);
            let at = if take_leaf { &mut leaf } else { &mut node };
            both += weight[*at];
            parent[*at] = made;
            *at += 1;
        }
        weight.push(both);
    }
    let mut depth = vec![0usize; 2 * n - 1];
    for i in (0..2 * n - 2).rev() {
        depth[i] = depth[parent[i]] + 1;
    }
    let mut many = vec![0usize; max + 1];
    for d in &depth[..n] {
        many[(*d).min(max)] += 1;
    }
    // Where codes were cut short, others have to become longer.
    let mut all: usize = (1..=max).map(|l| many[l] << (max - l)).sum();
    while all > 1 << max {
        many[max] -= 1;
        if let Some(l) = (1..max).rev().find(|l| many[*l] > 0) {
            many[l] -= 1;
            many[l + 1] += 2;
        }
        all -= 1;
    }
    let mut rarest = by.iter();
    for l in (1..=max).rev() {
        for (_, s) in rarest.by_ref().take(many[l]) {
            out[*s] = l as u8;
        }
    }
    out
}

/// The codes (first bit lowest) of these lengths.
fn codes(lengths: &[u8]) -> Vec<u32> {
    let mut many = [0u32; 16];
    for &l in lengths {
        many[usize::from(l)] += 1;
    }
    many[0] = 0;
    let mut next = [0u32; 16];
    let mut code = 0;
    for i in 1..16 {
        code = (code + many[i - 1]) << 1;
        next[i] = code;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                return 0;
            }
            let c = &mut next[usize::from(l)];
            *c += 1;
            (*c - 1).reverse_bits() >> (32 - u32::from(l))
        })
        .collect()
}

fn slot(base: &[u16], v: u16) -> usize {
    base.partition_point(|b| *b <= v) - 1
}

/// A match is marked by its highest bit; anything else is a byte.
const MATCH: u32 = 1 << 31;

fn parts(t: u32) -> (u16, u16) {
    ((t >> 16 & 0x1FF) as u16, (t & 0xFFFF) as u16 + 1)
}

/// One block: `tokens` say what `raw` is.
fn block(b: &mut Bits, tokens: &[u32], raw: &[u8]) {
    let (mut lit, mut dist) = ([0u32; 286], [0u32; 30]);
    lit[256] = 1;
    let mut extra = 0u64;
    for &t in tokens {
        if t & MATCH == 0 {
            lit[t as usize] += 1;
            continue;
        }
        let (n, d) = parts(t);
        let (l, d) = (slot(&LEN_BASE, n), slot(&DIST_BASE, d));
        lit[257 + l] += 1;
        dist[d] += 1;
        extra += u64::from(LEN_BITS[l]) + u64::from(DIST_BITS[d]);
    }
    let lit_len = lengths(&lit, 15);
    let mut dist_len = lengths(&dist, 15);
    if dist_len.iter().all(|l| *l == 0) {
        dist_len[0] = 1;
    }
    let n_lit = lit_len.iter().rposition(|l| *l > 0).unwrap_or(0).max(256) + 1;
    let n_dist = dist_len.iter().rposition(|l| *l > 0).unwrap_or(0) + 1;
    // The lengths, where several of the same are one symbol.
    let all: Vec<u8> = [&lit_len[..n_lit], &dist_len[..n_dist]].concat();
    let mut said: Vec<(usize, u32, u32)> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let same = all[i..].iter().take_while(|l| **l == all[i]).count();
        match (all[i], same) {
            (0, 11..) => {
                let n = same.min(138);
                said.push((18, n as u32 - 11, 7));
                i += n;
            }
            (0, 3..) => {
                said.push((17, same as u32 - 3, 3));
                i += same;
            }
            (l, 4..) if l > 0 => {
                let n = (same - 1).min(6);
                said.push((usize::from(l), 0, 0));
                said.push((16, n as u32 - 3, 2));
                i += n + 1;
            }
            (l, _) => {
                said.push((usize::from(l), 0, 0));
                i += 1;
            }
        }
    }
    let mut freq = [0u32; 19];
    for s in &said {
        freq[s.0] += 1;
    }
    let len_len = lengths(&freq, 7);
    let n_len = ORDER
        .iter()
        .rposition(|i| len_len[*i] > 0)
        .unwrap_or(0)
        .max(3)
        + 1;
    let cost = |f: &[u32], l: &[u8]| -> u64 {
        let both = f.iter().zip(l);
        both.map(|(f, l)| u64::from(*f) * u64::from(*l)).sum()
    };
    let fixed_len: Vec<u8> = (0..286)
        .map(|s| match s {
            144..256 => 9,
            256..280 => 7,
            _ => 8,
        })
        .collect();
    let head: u64 = 14 + 3 * n_len as u64 + said.iter().map(|s| u64::from(s.2)).sum::<u64>();
    let own =
        head + cost(&freq, &len_len) + cost(&lit, &lit_len) + cost(&dist, &dist_len) + extra;
    let fixed = cost(&lit, &fixed_len) + cost(&dist, &[5; 30]) + extra;
    if raw.len() as u64 * 8 + 80 < own.min(fixed) {
        for piece in raw.chunks(0xFFFF) {
            b.put(0, 3);
            b.align();
            let n = piece.len() as u32;
            b.put(n, 16);
            b.put(n ^ 0xFFFF, 16);
            b.out.extend_from_slice(piece);
        }
        return;
    }
    let (lit_len, dist_len) = if fixed <= own {
        b.put(0b010, 3);
        (fixed_len, vec![5; 30])
    } else {
        b.put(0b100, 3);
        b.put(n_lit as u32 - 257, 5);
        b.put(n_dist as u32 - 1, 5);
        b.put(n_len as u32 - 4, 4);
        for i in &ORDER[..n_len] {
            b.put(u32::from(len_len[*i]), 3);
        }
        let c = codes(&len_len);
        for (s, v, n) in said {
            b.put(c[s], u32::from(len_len[s]));
            b.put(v, n);
        }
        (lit_len, dist_len)
    };
    let (lit_code, dist_code) = match fixed <= own {
        // The fixed code has two more symbols, which count.
        true => {
            let mut l = lit_len.clone();
            l.extend([8, 8]);
            (codes(&l), codes(&dist_len))
        }
        false => (codes(&lit_len), codes(&dist_len)),
    };
    for &t in tokens {
        if t & MATCH == 0 {
            b.put(lit_code[t as usize], u32::from(lit_len[t as usize]));
            continue;
        }
        let (n, d) = parts(t);
        let l = slot(&LEN_BASE, n);
        b.put(lit_code[257 + l], u32::from(lit_len[257 + l]));
        b.put(u32::from(n - LEN_BASE[l]), u32::from(LEN_BITS[l]));
        let s = slot(&DIST_BASE, d);
        b.put(dist_code[s], u32::from(dist_len[s]));
        b.put(u32::from(d - DIST_BASE[s]), u32::from(DIST_BITS[s]));
    }
    b.put(lit_code[256], u32::from(lit_len[256]));
}

/// Finds what was there before.
struct Finder<'a> {
    data: &'a [u8],
    head: Vec<u32>,
    prev: Vec<u32>,
}

impl Finder<'_> {
    fn hash(&self, i: usize) -> usize {
        let d = &self.data[i..i + 3];
        let v = u32::from(d[0]) | u32::from(d[1]) << 8 | u32::from(d[2]) << 16;
        (v.wrapping_mul(0x9E37_79B1) >> 17) as usize
    }

    fn add(&mut self, i: usize) {
        if i + 3 <= self.data.len() {
            let h = self.hash(i);
            self.prev[i % WINDOW] = self.head[h];
            self.head[h] = i as u32;
        }
    }

    /// The longest match for what is at `i`: length (0: none) and distance.
    fn find(&self, i: usize) -> (usize, usize) {
        let most = LONGEST.min(self.data.len() - i);
        let (mut best, mut far) = (2, 0);
        if most < 3 {
            return (0, 0);
        }
        let mut at = self.head[self.hash(i)];
        for _ in 0..TRIES {
            if at == NONE {
                break;
            }
            let p = at as usize;
            if p >= i || i - p >= WINDOW {
                break;
            }
            // A longer one has to agree at this place first.
            if best >= most {
                break;
            }
            if self.data[p + best] == self.data[i + best] {
                let same = self.data[p..]
                    .iter()
                    .zip(&self.data[i..i + most])
                    .take_while(|(a, b)| a == b)
                    .count();
                if same > best {
                    (best, far) = (same, i - p);
                    if same >= GOOD {
                        break;
                    }
                }
            }
            let next = self.prev[p % WINDOW];
            if next != NONE && next >= at {
                break; // that place was used again since
            }
            at = next;
        }
        // Far away and short is not worth it.
        match best {
            3 if far > 4096 => (0, 0),
            n if far > 0 => (n, far),
            _ => (0, 0),
        }
    }
}

/// Packs `data` from `from` on; what is before that was packed already, and can be referred
/// to. Pieces that were packed one by one can be put together: all but the last end with a
/// whole byte.
pub fn deflate(data: &[u8], from: usize, last: bool) -> Vec<u8> {
    let data = &data[from.saturating_sub(WINDOW)..];
    let from = from.min(WINDOW);
    let mut f = Finder {
        data,
        head: vec![NONE; 1 << 15],
        prev: vec![NONE; WINDOW],
    };
    for i in 0..from {
        f.add(i);
    }
    let mut b = Bits::default();
    let mut tokens: Vec<u32> = Vec::with_capacity(BLOCK + 1);
    let (mut i, mut start) = (from, from);
    let mut found = None;
    while i < data.len() {
        let (n, far) = found.take().unwrap_or_else(|| f.find(i));
        f.add(i);
        if n >= 3 && n < GOOD && i + 1 < data.len() {
            // One byte later may be better.
            let next = f.find(i + 1);
            if next.0 > n {
                tokens.push(u32::from(data[i]));
                i += 1;
                found = Some(next);
                continue;
            }
        }
        if n >= 3 {
            tokens.push(MATCH | (n as u32) << 16 | (far as u32 - 1));
            for k in i + 1..i + n {
                f.add(k);
            }
            i += n;
        } else {
            tokens.push(u32::from(data[i]));
            i += 1;
        }
        if tokens.len() >= BLOCK {
            block(&mut b, &tokens, &data[start..i]);
            tokens.clear();
            start = i;
        }
    }
    if !tokens.is_empty() {
        block(&mut b, &tokens, &data[start..]);
    }
    if last {
        b.put(0b011, 3); // an empty block, the last one
        b.put(0, 7);
        b.align();
    } else {
        b.put(0, 3);
        b.align();
        b.out.extend_from_slice(&[0, 0, 0xFF, 0xFF]);
    }
    b.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::inflate::inflate;

    fn unpack(packed: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        inflate(&mut &packed[..], &mut |p| {
            out.extend_from_slice(p);
            Ok(())
        })
        .unwrap();
        out
    }

    fn noise(n: usize, few: u8) -> Vec<u8> {
        let mut x = 0x1234_5678u32;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 8) as u8 % few.max(1)
            })
            .collect()
    }

    #[test]
    fn what_is_packed_comes_out_again() {
        let text: Vec<u8> = (0..60_000)
            .flat_map(|i| format!("line {} of the file {}\n", i % 977, i * 7 % 13).into_bytes())
            .collect();
        for data in [
            Vec::new(),
            b"a".to_vec(),
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
            vec![0; 300_000],
            noise(200_000, 255),
            noise(200_000, 3),
            noise(70_000, 1),
            text.clone(),
        ] {
            let packed = deflate(&data, 0, true);
            assert!(unpack(&packed) == data, "{} bytes", data.len());
            assert!(packed.len() <= data.len() + data.len() / 1000 + 40);
        }
        assert!(deflate(&text, 0, true).len() < text.len() / 5);
        assert!(deflate(&vec![0; 300_000], 0, true).len() < 800);
        // In two pieces.
        let mut two = deflate(&text[..100_000], 0, false);
        two.extend(deflate(&text, 100_000, true));
        assert!(unpack(&two) == text);
    }

    #[test]
    fn code_lengths_stay_within_bounds() {
        // Powers of two make the deepest tree there is.
        let mut freq = vec![1u32; 2];
        while freq.len() < 30 {
            freq.push(freq.iter().sum::<u32>());
        }
        let l = lengths(&freq, 15);
        assert!(l.iter().all(|l| (1..=15).contains(l)));
        let all: u32 = l.iter().map(|l| 1u32 << (15 - u32::from(*l))).sum();
        assert_eq!(all, 1 << 15);
    }
}
