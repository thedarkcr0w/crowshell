//! Which tones sound how loud, for the visualizations.

use std::f32::consts::TAU;

/// Samples looked at.
pub const SIZE: usize = 2048;
pub const BARS: usize = 64;

/// The fast Fourier transform, in place: `re` and `im` are as long, a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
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
        let (ws, wc) = (-TAU / len as f32).sin_cos();
        for start in (0..n).step_by(len) {
            let (mut c, mut s) = (1.0f32, 0.0f32);
            for k in start..start + len / 2 {
                let m = k + len / 2;
                let (tr, ti) = (re[m] * c - im[m] * s, re[m] * s + im[m] * c);
                (re[m], im[m]) = (re[k] - tr, im[k] - ti);
                (re[k], im[k]) = (re[k] + tr, im[k] + ti);
                (c, s) = (c * wc - s * ws, c * ws + s * wc);
            }
        }
        len <<= 1;
    }
}

/// Bars that jump up with the sound and sink by themselves.
pub struct Spectrum {
    pub bars: [f32; BARS],
    /// How loud the deep tones are.
    pub bass: f32,
}

impl Default for Spectrum {
    fn default() -> Self {
        Self {
            bars: [0.0; BARS],
            bass: 0.0,
        }
    }
}

impl Spectrum {
    /// Looks at the last samples of one channel ([`SIZE`] of them), `dt` seconds after the
    /// last time.
    pub fn look(&mut self, samples: &[f32], rate: u32, dt: f32) {
        let mut re = vec![0.0f32; SIZE];
        let mut im = vec![0.0f32; SIZE];
        let from = SIZE.saturating_sub(samples.len());
        for (i, v) in samples.iter().rev().take(SIZE).rev().enumerate() {
            // Fading in and out: without edges there are no tones that are not there.
            let w = 0.5 - 0.5 * (TAU * i as f32 / SIZE as f32).cos();
            re[from + i] = v * w;
        }
        fft(&mut re, &mut im);
        let hz = rate.max(1) as f32 / SIZE as f32;
        let edge = |b: usize| 40.0 * (16_000.0f32 / 40.0).powf(b as f32 / BARS as f32);
        for b in 0..BARS {
            let a = ((edge(b) / hz) as usize).clamp(1, SIZE / 2 - 1);
            let z = ((edge(b + 1) / hz).ceil() as usize).clamp(a + 1, SIZE / 2);
            let top = (a..z).map(|k| re[k].hypot(im[k])).fold(0.0f32, f32::max) * 4.0 / SIZE as f32;
            // Higher tones are quieter in all music.
            let db = 20.0 * top.max(1e-6).log10() + b as f32 * 0.35;
            let v = ((db + 62.0) / 62.0).clamp(0.0, 1.0);
            let now = &mut self.bars[b];
            *now = match v > *now {
                true => *now + (v - *now) * (dt * 28.0).min(1.0),
                false => (*now - dt * 1.5).max(v),
            };
        }
        let bass = self.bars[..10].iter().sum::<f32>() / 10.0;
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

    #[test]
    fn a_tone_is_one_bar() {
        const RATE: u32 = 44_100;
        let tone: Vec<f32> = (0..SIZE)
            .map(|i| (i as f32 * 1000.0 * TAU / RATE as f32).sin() * 0.5)
            .collect();
        let mut s = Spectrum::default();
        for _ in 0..30 {
            s.look(&tone, RATE, 0.05);
        }
        let top = (0..BARS)
            .max_by(|a, b| s.bars[*a].total_cmp(&s.bars[*b]))
            .unwrap();
        let low = 40.0 * 400f32.powf(top as f32 / BARS as f32);
        let high = 40.0 * 400f32.powf((top + 1) as f32 / BARS as f32);
        assert!(low < 1030.0 && high > 970.0, "{low}-{high}");
        assert!(s.bars[5] < 0.3, "{}", s.bars[5]);
        for _ in 0..30 {
            s.look(&[0.0; SIZE], RATE, 0.05);
        }
        assert!(s.still());
    }
}
