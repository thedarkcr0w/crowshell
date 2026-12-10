//! Out-of-context WinEvent hooks (spec §5): window lifecycle and focus events from all
//! processes, delivered through this thread's message loop. No DLL is injected anywhere.
//!
//! Events are queued in a thread-local buffer and the owner window is notified with one
//! posted message per batch, so a burst of events (a browser renaming its window on every
//! media tick, say) produces one wake-up and one repaint rather than hundreds.

use core::cell::RefCell;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, GetWindowThreadProcessId, OBJID_WINDOW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

pub use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MENUPOPUPEND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART,
};

use crate::Hwnd;
use crate::window::Win;

/// One event about a window object.
#[derive(Clone, Copy, Debug)]
pub struct WinEvent {
    pub event: u32,
    pub hwnd: Hwnd,
    pub object: i32,
    pub child: i32,
}

impl WinEvent {
    /// True for events about a window itself, not one of its accessible children
    /// (carets, scroll bars, list items).
    pub fn is_window_itself(&self) -> bool {
        self.object == OBJID_WINDOW.0 && self.child == CHILDID_SELF as i32 && !self.hwnd.is_null()
    }
}

/// Upper bound on queued events between drains. If the UI thread falls behind, the oldest
/// events are dropped and `overflowed` is reported so the consumer can resynchronize.
const QUEUE_CAP: usize = 4096;
/// The window is told again after so many events that it did not take: the message that told
/// it may have been lost (in a handler that was busy, or a full message queue).
const AGAIN: usize = 64;

#[derive(Default)]
struct Queue {
    events: Vec<WinEvent>,
    /// So many since the last drain.
    dropped: usize,
    notify: Option<(Win, u32)>,
}

impl Queue {
    fn notify(&self) {
        if let Some((win, msg)) = self.notify {
            win.post(msg, 0, 0);
        }
    }
}

thread_local! {
    static QUEUE: RefCell<Queue> = RefCell::new(Queue::default());
}

unsafe extern "system" fn callback(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    QUEUE.with(|q| {
        // The borrow is never held across a call that pumps messages, so this cannot fail;
        // if it ever did, dropping the event and flagging overflow is the safe response.
        let Ok(mut q) = q.try_borrow_mut() else {
            return;
        };
        if q.events.len() >= QUEUE_CAP {
            q.dropped += 1;
            if q.dropped % AGAIN == 1 {
                q.notify();
            }
            return;
        }
        q.events.push(WinEvent {
            event,
            hwnd: Hwnd::from_raw(hwnd),
            object,
            child,
        });
        if q.events.len() == 1 || q.events.len() % AGAIN == 0 {
            q.notify();
        }
    });
}

/// An installed hook for one contiguous event range. Unhooks on drop.
/// Must be created and dropped on a thread that runs a message loop.
pub struct WinEventHook(HWINEVENTHOOK);

impl WinEventHook {
    /// Hooks `[min, max]` for all processes except our own. Keep ranges narrow:
    /// `EVENT_OBJECT_LOCATIONCHANGE` alone fires on every mouse move over some apps.
    pub fn install(min: u32, max: u32) -> crate::Result<Self> {
        // SAFETY: out-of-context hook with a static callback; no module handle is needed.
        let h = unsafe {
            SetWinEventHook(
                min,
                max,
                None,
                Some(callback),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if h.is_invalid() {
            return Err(crate::Error::from_thread());
        }
        Ok(Self(h))
    }
}

impl Drop for WinEventHook {
    fn drop(&mut self) {
        // SAFETY: the handle came from SetWinEventHook on this thread and is unhooked once.
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

struct Watched {
    hwnd: Hwnd,
    /// Covers its monitor; has a title bar (a maximized window that loses it goes fullscreen).
    state: (bool, bool),
    notify: (Win, u32),
}

thread_local! {
    static WATCHED: RefCell<Option<Watched>> = const { RefCell::new(None) };
}

/// Tells when a window starts or stops covering its monitor: an app in front went fullscreen,
/// or left it. Only Explorer sends appbars `ABN_FULLSCREENAPP`; this is for when it is not
/// there. Hooks `EVENT_OBJECT_LOCATIONCHANGE` for the window's own thread only, and looks at
/// nothing but the window's rectangle. One watch per thread.
/// <https://learn.microsoft.com/en-us/windows/win32/winauto/event-constants>
pub struct CoverWatch(#[expect(dead_code, reason = "unhooks on drop")] WinEventHook);

impl CoverWatch {
    /// `msg` is posted to `win` on every change.
    pub fn start(h: Hwnd, win: Win, msg: u32) -> crate::Result<Self> {
        let mut pid = 0u32;
        // SAFETY: a plain query; `pid` outlives the call.
        let thread = unsafe { GetWindowThreadProcessId(h.raw(), Some(&mut pid)) };
        if thread == 0 {
            return Err(crate::Error::from_thread());
        }
        // SAFETY: out-of-context hook with a static callback; no module handle is needed.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(moved),
                pid,
                thread,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.is_invalid() {
            return Err(crate::Error::from_thread());
        }
        WATCHED.set(Some(Watched {
            hwnd: h,
            state: cover_state(h),
            notify: (win, msg),
        }));
        Ok(Self(WinEventHook(hook)))
    }
}

fn cover_state(h: Hwnd) -> (bool, bool) {
    (crate::monitor::covered_by(h).is_some(), h.has_caption())
}

unsafe extern "system" fn moved(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return; // a caret, a scroll bar
    }
    WATCHED.with_borrow_mut(|w| {
        if let Some(w) = w
            && w.hwnd.raw() == hwnd
        {
            let state = cover_state(w.hwnd);
            if state != w.state {
                w.state = state;
                w.notify.0.post(w.notify.1, 0, 0);
            }
        }
    });
}

/// Sets the window that receives `msg` when the queue goes from empty to non-empty.
pub fn set_notify(win: Win, msg: u32) {
    QUEUE.with(|q| q.borrow_mut().notify = Some((win, msg)));
}

/// Takes all queued events. The `bool` is true if events were dropped since the last
/// drain, in which case the consumer must rebuild its state from scratch.
pub fn drain() -> (Vec<WinEvent>, bool) {
    QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        let overflowed = core::mem::take(&mut q.dropped) > 0;
        (core::mem::take(&mut q.events), overflowed)
    })
}
