//! What was asked to be played, taken in the order it was asked for: files read on threads come
//! back in any order. One waits for those asked before it, but not for long: a folder on a share
//! that is gone keeps whoever reads it waiting 20 s, and a song opened after it from the PC's
//! own drive should not wait that long. What comes later than that comes when it comes.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long what came waits for what was asked before it.
pub const PATIENCE: Duration = Duration::from_millis(1500);

pub struct Turns<T> {
    next: u64,
    /// Asked when, and what came of it.
    waiting: BTreeMap<u64, (Instant, Option<T>)>,
}

impl<T> Default for Turns<T> {
    fn default() -> Self {
        Self {
            next: 0,
            waiting: BTreeMap::new(),
        }
    }
}

impl<T> Turns<T> {
    /// Something more is asked for: its number.
    pub fn ask(&mut self, now: Instant) -> u64 {
        let n = self.next;
        self.next += 1;
        self.waiting.insert(n, (now, None));
        n
    }

    /// What came of `n`.
    pub fn came(&mut self, n: u64, it: T) {
        if let Some(w) = self.waiting.get_mut(&n) {
            w.1 = Some(it);
        }
    }

    /// Whether something asked for hasn't come yet.
    pub fn pending(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// What is to be taken now, in order, with its number; and when to look again for what
    /// waits for one that may yet come in time.
    pub fn ready(&mut self, now: Instant) -> (Vec<(u64, T)>, Option<Instant>) {
        let mut out = Vec::new();
        let mut blocked: Option<Instant> = None;
        let numbers: Vec<u64> = self.waiting.keys().copied().collect();
        for n in numbers {
            let (asked, came) = &self.waiting[&n];
            if came.is_some() {
                if blocked.is_some() {
                    continue;
                }
                if let Some((_, Some(it))) = self.waiting.remove(&n) {
                    out.push((n, it));
                }
            } else if now.saturating_duration_since(*asked) < PATIENCE {
                // Still in time: what comes after waits for it.
                blocked = blocked.or(Some(*asked + PATIENCE));
            }
        }
        // Nothing after it came: nothing to look at again for.
        let after = |at: Instant| self.waiting.values().any(|(a, c)| c.is_some() && *a >= at);
        let wake = blocked.filter(|b| after(*b - PATIENCE));
        (out, wake)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_far_one_does_not_hold_back_a_near_one_for_long() {
        let t0 = Instant::now();
        let ms = |m| t0 + Duration::from_millis(m);
        let mut t: Turns<&str> = Turns::default();
        let far = t.ask(ms(0));
        let near = t.ask(ms(100));
        assert!(t.pending());
        // The near one comes at once: it waits for the far one, which may yet come in time.
        t.came(near, "near");
        let (now, wake) = t.ready(ms(120));
        assert!(now.is_empty());
        assert_eq!(wake, Some(ms(0) + PATIENCE));
        // The far one is late: the near one goes.
        let (now, wake) = t.ready(ms(0) + PATIENCE);
        assert_eq!(now, [(near, "near")]);
        assert_eq!(wake, None);
        assert!(t.pending());
        // When the far one comes at last, it comes.
        t.came(far, "far");
        assert_eq!(t.ready(ms(20_000)).0, [(far, "far")]);
        assert!(!t.pending());
    }

    #[test]
    fn what_comes_in_time_keeps_its_order() {
        let t0 = Instant::now();
        let ms = |m| t0 + Duration::from_millis(m);
        let mut t: Turns<u32> = Turns::default();
        let (a, b, c) = (t.ask(ms(0)), t.ask(ms(1)), t.ask(ms(2)));
        t.came(c, 3);
        t.came(b, 2);
        assert_eq!(t.ready(ms(50)).0, []);
        t.came(a, 1);
        let (now, wake) = t.ready(ms(300));
        assert_eq!(now, [(a, 1), (b, 2), (c, 3)]);
        assert_eq!(wake, None);
        // Nothing waits behind one that hasn't come: nothing to look again for.
        let d = t.ask(ms(400));
        assert_eq!(t.ready(ms(401)), (Vec::new(), None));
        t.came(d, 4);
        assert_eq!(t.ready(ms(402)).0, [(d, 4)]);
        // Unknown numbers are nothing.
        t.came(99, 9);
        assert!(!t.pending());
    }
}
