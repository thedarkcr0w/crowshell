//! Faster and slower without higher and lower: pieces of the sound are laid over each other
//! where they fit best (WSOLA: waveform similarity overlap-add).

use std::collections::VecDeque;

/// Two channels, left and right in turn.
pub struct Stretch {
    speed: f32,
    rate: u32,
    /// What came in and is still needed.
    buf: VecDeque<f32>,
    /// Where the next piece is to be taken from, in frames of `buf`.
    next: f64,
    /// How the last piece would have gone on.
    tail: Vec<f32>,
}

impl Stretch {
    pub fn new() -> Self {
        Self {
            speed: 1.0,
            rate: 0,
            buf: VecDeque::new(),
            next: 0.0,
            tail: Vec::new(),
        }
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set(&mut self, speed: f32) {
        self.speed = speed.clamp(0.25, 4.0);
        self.clear();
    }

    /// What comes next has nothing to do with what was.
    pub fn clear(&mut self) {
        self.buf.clear();
        self.tail.clear();
        self.next = 0.0;
    }

    /// Takes sound of `rate` frames a second in; what is ready comes out.
    pub fn run(&mut self, rate: u32, samples: Vec<f32>) -> Vec<f32> {
        if (self.speed - 1.0).abs() < 1e-3 {
            return samples;
        }
        if rate != self.rate {
            self.rate = rate;
            self.clear();
        }
        self.buf.extend(samples);
        // Half a piece (they overlap by half), and how far around one looks for a fit.
        let half = (rate as usize / 50).max(16);
        let around = (rate as usize / 120).max(8);
        let mut out = Vec::new();
        loop {
            let at = self.next as usize;
            let need = at + around + 2 * half;
            if self.buf.len() / 2 < need {
                break;
            }
            let buf = self.buf.make_contiguous();
            let from = match self.tail.is_empty() {
                true => at,
                false => fit(buf, &self.tail, at.saturating_sub(around), at + around),
            };
            let piece = &buf[from * 2..(from + 2 * half) * 2];
            let (first, rest) = piece.split_at(half * 2);
            if self.tail.is_empty() {
                out.extend_from_slice(first);
            } else {
                for (i, (new, old)) in first.iter().zip(&self.tail).enumerate() {
                    let k = (i / 2) as f32 / half as f32;
                    out.push(old * (1.0 - k) + new * k);
                }
            }
            self.tail = rest.to_vec();
            self.next += half as f64 * f64::from(self.speed);
            // What lies before the next place is done with.
            let done = (self.next as usize).saturating_sub(around);
            let done = done.min(self.buf.len() / 2);
            self.buf.drain(..done * 2);
            self.next -= done as f64;
        }
        out
    }
}

/// The frame from `first` to `last` from which `buf` goes on most like `tail`.
fn fit(buf: &[f32], tail: &[f32], first: usize, last: usize) -> usize {
    let like = |from: usize, step: usize| {
        let (mut sum, mut energy) = (0.0f32, 1e-6f32);
        let b = &buf[from * 2..from * 2 + tail.len()];
        for (x, t) in b.chunks_exact(2 * step).zip(tail.chunks_exact(2 * step)) {
            let (x, t) = (x[0] + x[1], t[0] + t[1]);
            sum += x * t;
            energy += x * x;
        }
        sum / energy.sqrt()
    };
    let best = |places: &mut dyn Iterator<Item = usize>, step: usize| {
        places
            .map(|p| (p, like(p, step)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(first, |b| b.0)
    };
    // Roughly first, then exactly.
    let rough = best(&mut (first..=last).step_by(6), 4);
    let (a, b) = (rough.saturating_sub(5).max(first), (rough + 5).min(last));
    best(&mut (a..=b), 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn tone(hz: f32, seconds: f32) -> Vec<f32> {
        (0..(RATE as f32 * seconds) as usize)
            .flat_map(|i| {
                let v = (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * 0.5;
                [v, v]
            })
            .collect()
    }

    /// How high a tone is: counts where it goes up through zero.
    fn pitch(s: &[f32]) -> f32 {
        let left: Vec<f32> = s.iter().step_by(2).copied().collect();
        let n = left
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count();
        n as f32 * RATE as f32 / left.len() as f32
    }

    #[test]
    fn changes_the_time_and_not_the_pitch() {
        for speed in [0.5, 0.75, 1.25, 2.0] {
            let mut s = Stretch::new();
            s.set(speed);
            let input = tone(440.0, 2.0);
            let mut out = Vec::new();
            for part in input.chunks(2 * 1024) {
                out.extend(s.run(RATE, part.to_vec()));
            }
            let long = out.len() as f32 / 2.0 / RATE as f32;
            assert!(
                (long - 2.0 / speed).abs() < 0.12 / speed + 0.05,
                "{speed}: {long}"
            );
            assert!(
                (pitch(&out) - 440.0).abs() < 6.0,
                "{speed}: {}",
                pitch(&out)
            );
            // Nothing jumps.
            let jump = out
                .as_chunks::<2>()
                .0
                .windows(2)
                .map(|w| (w[1][0] - w[0][0]).abs())
                .fold(0.0f32, f32::max);
            assert!(jump < 0.08, "{speed}: {jump}");
        }
    }

    #[test]
    fn as_it_is_at_its_own_speed() {
        let mut s = Stretch::new();
        assert_eq!(s.run(RATE, vec![0.1, 0.2]), [0.1, 0.2]);
        assert_eq!(s.speed(), 1.0);
    }
}
