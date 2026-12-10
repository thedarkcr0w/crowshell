//! Giving memory back when a window comes to rest. Direct3D's software device keeps what it
//! drew a frame with (buffers, pieces of it: up to 10 MB), and the heap what was let go of;
//! two seconds after the last frame that goes back to Windows, and the next frame makes it
//! again, for half a millisecond. So do the copies of pictures that aren't seen any more. A window that draws all the time does it every 30 seconds.
//!
//! One timer for each thread that draws, only while there is something to give back; it needs
//! the thread's message loop, which windows have anyway.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_3/nf-dxgi1_3-idxgidevice3-trim>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-settimer>

use core::cell::Cell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// After the last frame.
const REST: Duration = Duration::from_secs(2);
/// For what is drawn again and again.
const AT_MOST: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct State {
    /// The timer that runs, if one does.
    timer: usize,
    /// The last frame.
    drawn: Option<Instant>,
    /// When memory was last given back; at first, the first frame.
    given: Option<Instant>,
}

thread_local! {
    static STATE: Cell<State> = const {
        Cell::new(State { timer: 0, drawn: None, given: None })
    };
}

/// A frame was drawn on this thread, or something to draw with was let go of.
pub(crate) fn later() {
    let mut s = STATE.get();
    let now = Instant::now();
    s.drawn = Some(now);
    s.given.get_or_insert(now);
    if s.timer == 0 {
        // SAFETY: a timer of this thread's, without a window; `tick` is called by its message
        // loop, on this thread.
        s.timer = unsafe { SetTimer(None, 0, REST.as_millis() as u32, Some(tick)) };
    }
    STATE.set(s);
}

unsafe extern "system" fn tick(_: HWND, _: u32, timer: usize, _: u32) {
    let mut s = STATE.get();
    // A little early is in time: not once more for a few milliseconds.
    let left = s
        .drawn
        .and_then(|t| REST.checked_sub(t.elapsed()))
        .unwrap_or_default();
    let resting = left < Duration::from_millis(50);
    // SAFETY: the timer that ran out, of this thread's: ended, or set to when there will have
    // been no frame for long enough.
    unsafe {
        if resting {
            s.timer = 0;
            let _ = KillTimer(None, timer);
        } else {
            SetTimer(None, timer, left.as_millis() as u32, Some(tick));
        }
    }
    let due = resting || s.given.is_none_or(|t| t.elapsed() >= AT_MOST);
    if due {
        s.given = Some(Instant::now());
    }
    STATE.set(s);
    if due {
        // What was not in the last frame: scrolled away, on another page.
        if let (true, Some(last)) = (resting, s.drawn) {
            crate::copies::release(|drawn| drawn + REST < last);
        }
        crate::target::trim(resting);
        crow_win32::process::trim_heaps();
    }
}
