//! Which tones sound how loud, as bars that jump up with the music and fall by their weight.

use std::f32::consts::TAU;

/// Samples looked at: some 85 ms.
pub const SIZE: usize = 4096;

/// How the bars behave.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Manner {
    pub count: usize,
    /// From this tone to that one, in Hz.
    pub range: (f32, f32),
    /// 0.25 to 4: how much a little sound shows.
    pub gain: f32,
    /// 0 to 1: how much a bar pulls its neighbours with it, and waits before it jumps.
    pub smooth: f32,
    /// 0.2 to 4: how heavy the bars are.
    pub weight: f32,
}

/// The fast Fourier transform, in place: `re` and `im` are as long, a power of two.
fn fft(re: &mut [f32], im: &mut [f32], turns: &[(f32, f32)]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (c, s) = turns[k * step];
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                (re[a], im[a]) = (re[a] + tr, im[a] + ti);
            }
        }
        len <<= 1;
    }
}

pub struct Spectrum {
    /// 0 to 1, low tones first.
    pub bars: Vec<f32>,
    /// How loud the deep tones are.
    pub bass: f32,
    /// How fast each bar falls.
    falls: Vec<f32>,
    /// The last [`SIZE`] samples, the oldest at `at`.
    ring: Vec<f32>,
    at: usize,
    window: Vec<f32>,
    turns: Vec<(f32, f32)>,
    re: Vec<f32>,
    im: Vec<f32>,
    fresh: Vec<f32>,
    /// What the music's loudness is evened out by.
    level: f32,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self {
            bars: Vec::new(),
            bass: 0.0,
            falls: Vec::new(),
            ring: vec![0.0; SIZE],
            at: 0,
            window: (0..SIZE)
                .map(|i| 0.5 - 0.5 * (TAU * i as f32 / SIZE as f32).cos())
                .collect(),
            turns: (0..SIZE / 2)
                .map(|k| {
                    let a = -TAU * k as f32 / SIZE as f32;
                    (a.cos(), a.sin())
                })
                .collect(),
            re: vec![0.0; SIZE],
            im: vec![0.0; SIZE],
            fresh: Vec::new(),
            level: 0.6,
        }
    }
}

impl Spectrum {
    pub fn hear(&mut self, samples: &[f32]) {
        for v in samples.iter().skip(samples.len().saturating_sub(SIZE)) {
            self.ring[self.at] = *v;
            self.at = (self.at + 1) % SIZE;
        }
    }

    /// The last `n` samples, for a wave.
    pub fn wave(&self, n: usize) -> Vec<f32> {
        (0..n.min(SIZE))
            .map(|i| self.ring[(self.at + SIZE - n + i) % SIZE])
            .collect()
    }

    /// Moves the bars on by `dt` seconds.
    pub fn look(&mut self, m: &Manner, rate: u32, dt: f32) {
        let n = m.count.max(1);
        self.bars.resize(n, 0.0);
        self.falls.resize(n, 0.0);
        self.fresh.resize(n, 0.0);
        for i in 0..SIZE {
            self.re[i] = self.ring[(self.at + i) % SIZE] * self.window[i];
            self.im[i] = 0.0;
        }
        fft(&mut self.re, &mut self.im, &self.turns);
        let hz = rate.max(1) as f32 / SIZE as f32;
        let (low, high) = (m.range.0.max(10.0), m.range.1.max(m.range.0 + 100.0));
        let octaves = (high / low).log2();
        let edge = |b: usize| low * (high / low).powf(b as f32 / n as f32) / hz;
        let loud = |k: usize| {
            let k = k.min(SIZE / 2 - 1);
            self.re[k].hypot(self.im[k])
        };
        let mut top = 0.0f32;
        for b in 0..n {
            let (from, to) = (edge(b), edge(b + 1));
            let v = if to - from < 1.5 {
                // Less than a tone the transform tells apart: between two of them.
                let x = (from + to) / 2.0;
                let k = x.floor();
                let t = x - k;
                loud(k as usize) * (1.0 - t) + loud(k as usize + 1) * t
            } else {
                (from.round() as usize..=to.floor() as usize)
                    .map(loud)
                    .fold(0.0, f32::max)
            };
            // Higher tones are quieter in all music.
            let tilt = (b as f32 + 0.5) / n as f32 * octaves * 2.8;
            let db = 20.0 * (v * 4.0 / SIZE as f32).max(1e-6).log10() + tilt;
            let x = ((db + 58.0) / 58.0).clamp(0.0, 1.3);
            self.fresh[b] = x;
            top = top.max(x);
        }
        // Quiet music is made a little more of, over some seconds.
        if top > 0.08 {
            let k = if top > self.level { 2.5 } else { 0.25 };
            self.level += (top - self.level) * (dt * k).min(1.0);
        }
        let gain = m.gain * (0.86 / self.level.max(0.25));
        for v in &mut self.fresh {
            *v = (v.powf(1.5) * gain).min(1.0);
        }
        // Neighbours come along: forth and back, each by a part of the one before.
        let pull = 0.55 + 0.38 * m.smooth;
        if m.smooth > 0.0 {
            let mut k = 0.0f32;
            for v in self.fresh.iter_mut() {
                k = (k * pull).max(*v);
                *v = k;
            }
            k = 0.0;
            for v in self.fresh.iter_mut().rev() {
                k = (k * pull).max(*v);
                *v = k;
            }
        }
        let rise = 46.0 - 30.0 * m.smooth;
        for ((bar, fall), v) in self.bars.iter_mut().zip(&mut self.falls).zip(&self.fresh) {
            if *v > *bar {
                *bar += (*v - *bar) * (dt * rise).min(1.0);
                *fall = 0.0;
            } else {
                *fall += 5.2 * m.weight * dt;
                *bar = (*bar - *fall * dt).max(*v);
            }
        }
        let deep = (n / 6).max(1);
        let bass = self.bars[..deep].iter().sum::<f32>() / deep as f32;
        self.bass += (bass - self.bass) * (dt * 14.0).min(1.0);
    }

    /// Nothing is seen of it any more.
    pub fn still(&self) -> bool {
        self.bars.iter().all(|b| *b < 0.004)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn manner() -> Manner {
        Manner {
            count: 48,
            range: (40.0, 16_000.0),
            gain: 1.0,
            smooth: 0.0,
            weight: 1.0,
        }
    }

    #[test]
    fn a_tone_is_one_place() {
        let tone: Vec<f32> = (0..SIZE)
            .map(|i| (i as f32 * 1000.0 * TAU / RATE as f32).sin() * 0.4)
            .collect();
        let mut s = Spectrum::default();
        s.hear(&tone);
        for _ in 0..40 {
            s.look(&manner(), RATE, 0.02);
        }
        let top = (0..48).max_by(|a, b| s.bars[*a].total_cmp(&s.bars[*b]));
        let hz = 40.0 * 400f32.powf((top.unwrap() as f32 + 0.5) / 48.0);
        assert!((850.0..1150.0).contains(&hz), "{hz}");
        assert!(s.bars[4] < 0.3, "{}", s.bars[4]);
        // Silence: the bars fall, and lie still.
        s.hear(&[0.0; SIZE]);
        for _ in 0..200 {
            s.look(&manner(), RATE, 0.02);
        }
        assert!(s.still());
    }

    #[test]
    fn neighbours_come_along() {
        let tone: Vec<f32> = (0..SIZE)
            .map(|i| (i as f32 * 1000.0 * TAU / RATE as f32).sin() * 0.4)
            .collect();
        let m = Manner {
            smooth: 0.8,
            ..manner()
        };
        let mut s = Spectrum::default();
        s.hear(&tone);
        for _ in 0..40 {
            s.look(&m, RATE, 0.02);
        }
        let top = (0..48)
            .max_by(|a, b| s.bars[*a].total_cmp(&s.bars[*b]))
            .unwrap();
        assert!(s.bars[top + 2] > s.bars[top] * 0.5);
    }
}
