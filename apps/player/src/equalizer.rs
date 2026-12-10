//! The equalizer: ten bands, an octave apart, for two channels.

use std::f32::consts::TAU;

/// The middle of each band, in Hz.
pub const BANDS: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// How much louder or quieter a band can be, in dB.
pub const MOST: f32 = 12.0;

pub type Gains = [f32; 10];

pub const PRESETS: [(&str, Gains); 8] = [
    ("Flat", [0.0; 10]),
    ("Rock", [5.0, 4.0, 2.5, 0.5, -1.0, -0.5, 1.5, 3.0, 4.0, 4.5]),
    ("Pop", [-1.0, 0.5, 2.0, 3.0, 3.0, 2.0, 0.5, 0.0, -0.5, -1.0]),
    ("Jazz", [3.0, 2.5, 1.0, 1.5, -1.0, -1.0, 0.0, 1.0, 2.5, 3.0]),
    (
        "Classical",
        [3.5, 3.0, 2.0, 1.0, -0.5, -0.5, 0.0, 1.5, 2.5, 3.0],
    ),
    (
        "Dance",
        [6.0, 5.0, 3.0, 0.0, 0.0, -2.0, -2.5, -2.0, 0.0, 1.0],
    ),
    ("Bass", [7.0, 6.0, 4.5, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
    (
        "Voice",
        [-3.0, -2.0, 0.0, 2.0, 4.0, 4.5, 3.5, 2.0, 0.0, -1.5],
    ),
];

/// One band: a peak in the response.
#[derive(Clone, Copy, Default)]
struct Filter {
    b: [f32; 3],
    a: [f32; 2],
    /// What it remembers, for each channel.
    x: [[f32; 2]; 2],
    y: [[f32; 2]; 2],
}

impl Filter {
    /// From Robert Bristow-Johnson's "Audio EQ Cookbook": a peaking filter.
    fn set(&mut self, rate: f32, hz: f32, db: f32) {
        let w = TAU * (hz / rate).min(0.49);
        let k = 10f32.powf(db / 40.0);
        let alpha = w.sin() / (2.0 * 1.1);
        let a0 = 1.0 + alpha / k;
        self.b = [
            (1.0 + alpha * k) / a0,
            -2.0 * w.cos() / a0,
            (1.0 - alpha * k) / a0,
        ];
        self.a = [-2.0 * w.cos() / a0, (1.0 - alpha / k) / a0];
    }

    fn run(&mut self, channel: usize, v: f32) -> f32 {
        let (x, y) = (&mut self.x[channel], &mut self.y[channel]);
        let out = self.b[0] * v + self.b[1] * x[0] + self.b[2] * x[1]
            - self.a[0] * y[0]
            - self.a[1] * y[1];
        *x = [v, x[0]];
        *y = [out, y[0]];
        out
    }
}

#[derive(Default)]
pub struct Equalizer {
    gains: Option<Gains>,
    rate: u32,
    filters: [Filter; 10],
    /// Makes room for what gets louder.
    before: f32,
}

impl Equalizer {
    pub fn set(&mut self, gains: Option<Gains>) {
        self.gains = gains.filter(|g| g.iter().any(|v| v.abs() > 0.05));
        self.tune(self.rate);
    }

    fn tune(&mut self, rate: u32) {
        self.rate = rate;
        let Some(g) = self.gains else { return };
        for (f, (hz, db)) in self.filters.iter_mut().zip(BANDS.iter().zip(g)) {
            f.set(rate.max(1) as f32, *hz, db);
        }
        let loudest = g.iter().fold(0.0f32, |m, v| m.max(*v));
        self.before = 10f32.powf(-loudest / 20.0);
    }

    /// Changes samples (left, right, ...) of sound with `rate` of them a second.
    pub fn run(&mut self, rate: u32, samples: &mut [f32]) {
        if rate != self.rate {
            self.tune(rate);
        }
        if self.gains.is_none() {
            return;
        }
        for frame in samples.as_chunks_mut::<2>().0 {
            for (c, v) in frame.iter_mut().enumerate() {
                *v = self
                    .filters
                    .iter_mut()
                    .fold(*v * self.before, |v, f| f.run(c, v));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How loud a tone comes out.
    fn loud(gains: Gains, hz: f32) -> f32 {
        const RATE: f32 = 48_000.0;
        let mut s: Vec<f32> = (0..9600)
            .flat_map(|i| {
                let v = (i as f32 * hz * TAU / RATE).sin() * 0.2;
                [v, v]
            })
            .collect();
        let mut e = Equalizer::default();
        e.set(Some(gains));
        e.run(RATE as u32, &mut s);
        s[9600..].iter().fold(0.0f32, |m, v| m.max(v.abs())) / 0.2
    }

    #[test]
    fn a_band_changes_its_own_tones() {
        assert_eq!(loud([0.0; 10], 1000.0).round(), 1.0);
        let mut quiet = [0.0; 10];
        quiet[5] = -12.0;
        assert!((loud(quiet, 1000.0) - 0.25).abs() < 0.03);
        assert!(loud(quiet, 60.0) > 0.95);
        // What is louder is not too loud: everything else is quieter.
        let mut bass = [0.0; 10];
        bass[1] = 12.0;
        assert!((loud(bass, 62.0) - 1.0).abs() < 0.06);
        assert!((loud(bass, 7900.0) - 0.25).abs() < 0.03);
    }
}
