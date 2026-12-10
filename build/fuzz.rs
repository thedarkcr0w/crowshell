//! For tests that feed what reads other programs' bytes with damaged and made-up ones: always
//! the same ones, so a failure comes again. `CROWSHELL_FUZZ=1000` goes a thousand times as far.
//! (A module of a crate's tests: `#[cfg(test)] #[path = ".../build/fuzz.rs"] mod fuzz;`)
#![allow(dead_code)]

/// How many rounds: `n`, or more when asked for.
pub fn rounds(n: u64) -> u64 {
    let more = std::env::var("CROWSHELL_FUZZ").ok();
    n * more.and_then(|m| m.parse().ok()).unwrap_or(1)
}

/// Gives a parser samples, damaged, and now and then bytes that are nothing at all.
pub fn feed(n: u64, samples: &[&[u8]], mut f: impl FnMut(&[u8])) {
    for seed in 0..rounds(n) {
        let mut g = Rng::new(seed);
        let b = match g.one_in(10) {
            true => g.bytes(600),
            false => {
                let b = g.pick(samples);
                g.damaged(b)
            }
        };
        f(&b);
    }
}

/// Random numbers (xorshift64*), the same for the same seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut r = Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        r.number();
        r
    }

    /// Any number.
    pub fn any(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Below `n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.any() >> 32) as usize % n.max(1)
    }

    /// Once in `n` times.
    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    pub fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }

    /// A number: small, huge, or at an edge.
    pub fn number(&mut self) -> i64 {
        match self.below(6) {
            0..=2 => self.below(20) as i64,
            3 => self.below(100_000) as i64 - 50_000,
            4 => *self.pick(&EDGES),
            _ => self.any() as i64,
        }
    }

    pub fn bytes(&mut self, most: usize) -> Vec<u8> {
        let n = self.below(most + 1);
        (0..n).map(|_| self.any() as u8).collect()
    }

    /// Bytes with a few things about them changed.
    pub fn damage(&mut self, b: &mut Vec<u8>) {
        for _ in 0..=self.below(4) {
            let at = self.below(b.len() + 1);
            let long = if self.one_in(4) { 200 } else { 8 };
            let n = (1 + self.below(long)).min(b.len() - at);
            match self.below(10) {
                0 if n > 0 => b[at] ^= 1 << self.below(8),
                1 if n > 0 => b[at] = self.any() as u8,
                2 if n > 0 => b[at] = *self.pick(&[0, 1, 0x7F, 0x80, 0xFF, b'\n', b'0', b'"']),
                3 => drop(b.drain(at..at + n)),
                4 => b.truncate(at),
                // The same again, a few times or many.
                5 => {
                    let times = if self.one_in(8) { 200 } else { 2 };
                    let part = b[at..at + n].repeat(times);
                    b.splice(at..at, part);
                }
                // A part of it somewhere else.
                6 => {
                    let part = b[at..at + n].to_vec();
                    let to = self.below(b.len() + 1);
                    b.splice(to..to, part);
                }
                // Numbers in it.
                7 => {
                    let v = self.number().to_le_bytes();
                    let w = *self.pick(&[2, 4, 8]);
                    for (to, v) in b[at..].iter_mut().zip(&v[..w]) {
                        *to = *v;
                    }
                }
                8 => {
                    let t = self.number().to_string();
                    b.splice(at..at + n.min(2), t.into_bytes());
                }
                _ => {
                    let t = *self.pick(&ODD);
                    b.splice(at..at, t.bytes());
                }
            }
        }
    }

    /// A sample, damaged.
    pub fn damaged(&mut self, b: &[u8]) -> Vec<u8> {
        let mut b = b.to_vec();
        self.damage(&mut b);
        b
    }

    /// [`Rng::damage`] for text.
    pub fn damage_text(&mut self, s: &str) -> String {
        String::from_utf8_lossy(&self.damaged(s.as_bytes())).into_owned()
    }

    /// Text put together from pieces.
    pub fn text(&mut self, pieces: &[&str], most: usize) -> String {
        let mut s = String::new();
        for _ in 0..self.below(most + 1) {
            match self.below(12) {
                0 => s.push_str(&self.number().to_string()),
                1 => s.push_str(self.pick(&ODD)),
                _ => s.push_str(self.pick(pieces)),
            }
        }
        s
    }
}

const EDGES: [i64; 16] = [
    -1,
    i64::MIN,
    i64::MAX,
    i32::MIN as i64,
    i32::MAX as i64,
    u32::MAX as i64,
    i32::MAX as i64 + 1,
    u32::MAX as i64 + 1,
    0xFFFF,
    0x8000,
    0x7FFF,
    0x1_0000,
    0xFF,
    0x100,
    0x80,
    0x7F,
];

/// Text that is seldom thought of.
const ODD: [&str; 24] = [
    "ä",
    "ß",
    "İ",
    "ﬁ",
    "Ⅷ",
    "日本",
    "😀",
    "👨\u{200D}👩\u{200D}👧",
    "e\u{301}",
    "\u{FE0F}",
    "\u{200B}",
    "\u{202E}",
    "\u{FEFF}",
    "\u{FFFD}",
    "\u{0}",
    "\r\n",
    "\n",
    "\t",
    "=",
    "\"",
    "\\",
    "-",
    "1e999",
    "NaN",
];
