//! A value with a stamp that is another one after every change, for whoever keeps what was
//! worked out from it: the order of 100,000 files takes 150 ms, which is not to be spent on
//! each key.

use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub struct Stamped<T> {
    value: T,
    stamp: u64,
}

impl<T> Stamped<T> {
    /// Never the same for two values that may differ.
    pub fn stamp(&self) -> u64 {
        self.stamp
    }
}

impl<T> Deref for Stamped<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Stamped<T> {
    fn deref_mut(&mut self) -> &mut T {
        static LAST: AtomicU64 = AtomicU64::new(0);
        self.stamp = LAST.fetch_add(1, Relaxed) + 1;
        &mut self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_is_seen() {
        let mut a = Stamped::<Vec<u32>>::default();
        let mut b = Stamped::<Vec<u32>>::default();
        assert_eq!(a.stamp(), b.stamp()); // and so are they
        a.push(1);
        b.push(2);
        assert_ne!(a.stamp(), b.stamp());
        let before = a.stamp();
        assert_eq!((a.len(), a[0], a.stamp()), (1, 1, before));
        *a = Vec::new();
        assert_ne!(a.stamp(), before);
    }
}
