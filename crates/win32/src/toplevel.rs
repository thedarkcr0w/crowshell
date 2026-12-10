//! Which top-level windows belong in a taskbar or window list (spec §5: account for owned,
//! tool and cloaked windows).
//!
//! These rules approximate Explorer's and are a hypothesis to be checked against the stock
//! taskbar on each supported build (see `docs/spec/spec-review-v0.1.md`).

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetWindow, GetWindowLongPtrW,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::{Hwnd, dwm, process};

/// Why a window is or is not listed. Kept as an enum so tests and diagnostics can say why.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Eligibility {
    Listed,
    NotTopLevel,
    Invisible,
    Cloaked,
    ToolWindow,
    Owned,
    NoActivate,
    Untitled,
    OwnProcess,
}

pub fn is_top_level(h: Hwnd) -> bool {
    // SAFETY: stale handles return null, which compares unequal.
    Hwnd::from_raw(unsafe { GetAncestor(h.raw(), GA_ROOT) }) == h
}

pub fn eligibility(h: Hwnd) -> Eligibility {
    if !is_top_level(h) {
        return Eligibility::NotTopLevel;
    }
    if !h.is_visible() {
        return Eligibility::Invisible;
    }
    if dwm::is_cloaked(h) {
        return Eligibility::Cloaked;
    }
    if h.process_id() == Some(process::current_pid()) {
        return Eligibility::OwnProcess;
    }
    // SAFETY: stale handles return 0.
    let ex = unsafe { GetWindowLongPtrW(h.raw(), GWL_EXSTYLE) } as u32;
    let app_window = ex & WS_EX_APPWINDOW.0 != 0;
    if !app_window {
        if ex & WS_EX_TOOLWINDOW.0 != 0 {
            return Eligibility::ToolWindow;
        }
        if ex & WS_EX_NOACTIVATE.0 != 0 {
            return Eligibility::NoActivate;
        }
        // SAFETY: returns Err (null) when there is no owner.
        if unsafe { GetWindow(h.raw(), GW_OWNER) }.is_ok_and(|o| !o.is_invalid()) {
            return Eligibility::Owned;
        }
        if h.title().is_empty() {
            return Eligibility::Untitled;
        }
    }
    Eligibility::Listed
}

/// All current top-level windows in z-order (topmost first).
pub fn enumerate() -> Vec<Hwnd> {
    unsafe extern "system" fn push(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam is the `&mut Vec<Hwnd>` passed below, valid for the whole enumeration.
        let v = unsafe { &mut *(lparam.0 as *mut Vec<Hwnd>) };
        v.push(Hwnd::from_raw(hwnd));
        BOOL::from(true)
    }
    let mut v: Vec<Hwnd> = Vec::with_capacity(256);
    // SAFETY: the callback only uses lparam as the vector above, which outlives the call.
    let _ = unsafe { EnumWindows(Some(push), LPARAM(&mut v as *mut Vec<Hwnd> as isize)) };
    v
}

/// Posts a message to every window of CrowShell's, in this process and the others.
pub fn tell_crowshell(id: u32) {
    for h in enumerate() {
        if h.class_name().starts_with("CrowShell.") {
            h.post(id, 0, 0);
        }
    }
}
