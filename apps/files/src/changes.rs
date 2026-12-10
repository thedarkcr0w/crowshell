//! When a folder is read again whose contents change: once it has been quiet for a moment,
//! or, when it never is (a program writes into it all the time), every now and then: not so
//! often where reading it takes long. (Pure; unit tested.)

use std::time::{Duration, Instant};

/// A folder that never rests is read again after this at the latest...
const AT_LEAST: Duration = Duration::from_secs(2);
/// ...or after so many times as long as reading it takes.
const TIMES: u32 = 20;

#[derive(Default)]
pub struct Changes {
    /// The first change since it was read.
    first: Option<Instant>,
    /// How long reading it took.
    took: Duration,
}

impl Changes {
    /// Something changed. Whether to wait again for a quiet moment; no: the one that is
    /// waited for already is taken.
    pub fn wait(&mut self, now: Instant) -> bool {
        let first = *self.first.get_or_insert(now);
        now.duration_since(first) < AT_LEAST.max(self.took * TIMES)
    }

    /// It was read again.
    pub fn looked(&mut self, took: Duration) {
        self.first = None;
        self.took = took;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When a folder is read that changes every 50 ms, where a quiet moment is 150 ms.
    fn reads(took: Duration, for_ms: u64) -> Vec<u64> {
        let (mut c, start) = (Changes::default(), Instant::now());
        let (mut timer, mut out) = (None, Vec::new());
        for ms in (0..for_ms).step_by(10) {
            if timer.is_some_and(|t| t <= ms) {
                timer = None;
                c.looked(took);
                out.push(ms);
            }
            if ms % 50 == 0 && (c.wait(start + Duration::from_millis(ms)) || timer.is_none()) {
                timer = Some(ms + 150);
            }
        }
        out
    }

    #[test]
    fn a_folder_that_never_rests_is_read_now_and_then() {
        let quick = reads(Duration::from_millis(1), 10_000);
        assert!(quick.len() >= 4, "{quick:?}");
        let gaps = quick.windows(2).map(|w| w[1] - w[0]);
        assert!(gaps.max().unwrap() <= 2300, "{quick:?}");
        // One that takes a second to read: every twenty.
        let slow = reads(Duration::from_secs(1), 60_000);
        assert!(slow.len() <= 4, "{slow:?}");
        // One change, after which it is quiet.
        let mut c = Changes::default();
        assert!(c.wait(Instant::now()));
    }
}
