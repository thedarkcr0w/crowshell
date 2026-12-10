//! The copies of pictures that Direct2D draws from: one of each [`crate::Image`], made when it
//! is first drawn, and let go of when it wasn't for a while ([`crate::rest`]): scrolled away, on another page.

use core::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;

struct Made {
    /// Which target's it is.
    target: u64,
    bitmap: ID2D1Bitmap,
    drawn: Instant,
}

/// The copy of one picture, if there is one now.
#[derive(Default)]
pub(crate) struct Copy(Rc<RefCell<Option<Made>>>);

thread_local! {
    /// This thread's.
    static ALL: RefCell<Vec<Weak<RefCell<Option<Made>>>>> = const { RefCell::new(Vec::new()) };
    /// When this thread last drew a frame.
    static FRAMED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// A frame was drawn.
pub(crate) fn framed() {
    FRAMED.set(Some(Instant::now()));
}

/// Lets go of the copies that were in no frame of the last two seconds before the last one.
pub(crate) fn release_unseen() {
    if let Some(last) = FRAMED.get() {
        release(|drawn| drawn + Duration::from_secs(2) < last);
    }
}

impl Copy {
    /// The copy for a target, which is drawn now.
    pub fn get(&self, target: u64) -> Option<ID2D1Bitmap> {
        let mut made = self.0.borrow_mut();
        let m = made.as_mut().filter(|m| m.target == target)?;
        m.drawn = Instant::now();
        Some(m.bitmap.clone())
    }

    /// `goes`: it may be let go of when it isn't seen.
    pub fn set(&self, target: u64, bitmap: ID2D1Bitmap, goes: bool) {
        let made = Made {
            target,
            bitmap,
            drawn: Instant::now(),
        };
        if self.0.replace(Some(made)).is_some() || !goes {
            return; // noted already, or not to be
        }
        ALL.with_borrow_mut(|all| {
            if all.len() == all.capacity() {
                all.retain(|w| w.strong_count() > 0);
            }
            all.push(Rc::downgrade(&self.0));
        });
    }

    pub fn release(&self) {
        // It stays among `ALL`; another one for it is then noted twice, which does no harm.
        self.0.take();
    }
}

/// Lets go of the copies that `which` is true for, given when they were last drawn.
pub(crate) fn release(which: impl Fn(Instant) -> bool) {
    ALL.with_borrow_mut(|all| {
        all.retain(|w| {
            let Some(c) = w.upgrade() else { return false };
            let mut made = c.borrow_mut();
            let go = made.as_ref().is_none_or(|m| which(m.drawn));
            if go {
                *made = None;
            }
            !go
        });
    });
}
