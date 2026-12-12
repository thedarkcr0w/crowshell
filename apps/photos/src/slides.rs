//! The slideshow's ways, as Windows Photo Viewer had them in its menu: paused or playing, slow,
//! medium or fast, in order or shuffled, over again at the end or not. Kept in `photos.ini`.

/// How long a picture stays, slow to fast.
pub const SPEEDS: [(&str, u32); 3] = [("Slow", 8000), ("Medium", 4000), ("Fast", 2000)];

pub struct Slides {
    pub on: bool,
    pub paused: bool,
    /// Which of `SPEEDS`.
    pub speed: usize,
    pub shuffle: bool,
    /// From the start again after the last.
    pub looping: bool,
    /// Shuffled: the pictures still to come this time round, the next last.
    left: Vec<usize>,
    /// Shuffled: how many pictures there were when `left` was made.
    of: usize,
    seed: u64,
}

impl Default for Slides {
    fn default() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9, |d| d.as_nanos() as u64);
        Self {
            on: false,
            paused: false,
            speed: 1,
            shuffle: false,
            looping: true,
            left: Vec::new(),
            of: 0,
            seed: seed | 1,
        }
    }
}

impl From<&crow_config::photos::Photos> for Slides {
    /// As the last window left them.
    fn from(k: &crow_config::photos::Photos) -> Self {
        Self {
            speed: usize::from(k.slide_speed),
            shuffle: k.shuffle,
            looping: k.looping,
            ..Default::default()
        }
    }
}

impl Slides {
    pub fn ms(&self) -> u32 {
        SPEEDS[self.speed.min(SPEEDS.len() - 1)].1
    }

    /// It starts, or starts again: from the picture that is open.
    pub fn start(&mut self) {
        (self.on, self.paused) = (true, false);
        self.left.clear();
        self.of = 0;
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
        self.left.clear();
        self.of = 0;
    }

    /// The picture after `now` of `len`, or `None` when the show is over.
    pub fn next(&mut self, now: usize, len: usize) -> Option<usize> {
        if len < 2 {
            return None;
        }
        if !self.shuffle {
            return match now + 1 < len {
                true => Some(now + 1),
                false => self.looping.then_some(0),
            };
        }
        if self.of != len {
            // At the start, or pictures came or went: a round of all the others.
            self.deal(now, len);
        } else if self.left.is_empty() {
            if !self.looping {
                return None;
            }
            self.deal(now, len);
        }
        self.left.pop()
    }

    /// Shuffles all pictures but the one that is open.
    fn deal(&mut self, now: usize, len: usize) {
        self.left = (0..len).filter(|&i| i != now).collect();
        for i in (1..self.left.len()).rev() {
            let j = (self.random() % (i as u64 + 1)) as usize;
            self.left.swap(i, j);
        }
        self.of = len;
    }

    /// xorshift64.
    fn random(&mut self) -> u64 {
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed = x;
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_order_it_goes_round_or_ends() {
        let mut s = Slides::default();
        s.start();
        assert_eq!(s.next(0, 3), Some(1));
        assert_eq!(s.next(2, 3), Some(0));
        s.looping = false;
        assert_eq!(s.next(1, 3), Some(2));
        assert_eq!(s.next(2, 3), None);
        assert_eq!(s.next(0, 1), None);
        assert_eq!(s.next(0, 0), None);
    }

    #[test]
    fn shuffled_each_picture_comes_once_a_round() {
        let mut s = Slides::default();
        s.set_shuffle(true);
        s.start();
        let mut now = 4;
        let mut seen = vec![now];
        for _ in 0..9 {
            now = s.next(now, 10).unwrap();
            seen.push(now);
        }
        seen.sort_unstable();
        assert_eq!(seen, (0..10).collect::<Vec<_>>());
        // Round again, never the same twice in a row.
        for _ in 0..50 {
            let next = s.next(now, 10).unwrap();
            assert!(next < 10);
            assert_ne!(next, now);
            now = next;
        }
        // Without looping, a round is all there is.
        s.looping = false;
        s.start();
        let mut n = 0;
        while let Some(i) = s.next(now, 10) {
            now = i;
            n += 1;
        }
        assert_eq!(n, 9);
    }

    #[test]
    fn shuffled_after_pictures_went_it_stays_within_them() {
        let mut s = Slides::default();
        s.set_shuffle(true);
        s.start();
        s.next(0, 10);
        for _ in 0..20 {
            assert!(s.next(0, 3).unwrap() < 3);
        }
    }

    #[test]
    fn speeds() {
        let mut s = Slides::default();
        assert_eq!(s.ms(), 4000);
        s.speed = 0;
        assert_eq!(s.ms(), 8000);
        s.speed = 9;
        assert_eq!(s.ms(), 2000);
    }
}
