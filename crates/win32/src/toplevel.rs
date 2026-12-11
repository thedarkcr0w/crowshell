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

use crate::{Hwnd, PxRect, dwm, process};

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

/// Whether Alt+Tab goes to a window: those that have a button on the taskbar, and those that
/// belong to a window nobody sees, which is how programs make ones without a button.
/// <https://devblogs.microsoft.com/oldnewthing/20071008-00/?p=24863>
pub fn in_switcher(h: Hwnd) -> bool {
    match eligibility(h) {
        Eligibility::Listed => true,
        Eligibility::Owned => {
            let owner = |h: Hwnd| {
                // SAFETY: returns Err (null) when there is no owner.
                let o = unsafe { GetWindow(h.raw(), GW_OWNER) }.ok()?;
                (!o.is_invalid()).then(|| Hwnd::from_raw(o))
            };
            // Owners can't go around in circles; a few are more than there are.
            let mut all = std::iter::successors(owner(h), |o| owner(*o)).take(16);
            !h.title().is_empty() && !all.any(|o| o.is_visible() && !dwm::is_cloaked(o))
        }
        _ => false,
    }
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

/// The window that Windows shows `h` in place of: one of a program that doesn't answer is
/// hidden, and a "ghost window" of Windows' own with the same place and title stands there, to
/// which "(Not Responding)" is added in the user's language. `None` for all other windows, and
/// where it can't be told.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-disableprocesswindowsghosting>
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-ishungappwindow>
pub fn behind(h: Hwnd) -> Option<Hwnd> {
    if !is_ghost(h) {
        return None;
    }
    let hung = enumerate().into_iter().filter(|w| *w != h && w.is_hung());
    let hung: Vec<_> = hung.map(|w| (w, w.title(), w.rect())).collect();
    haunts(&h.title(), h.rect(), &hung)
}

/// Whether Windows made this window in place of one that doesn't answer.
fn is_ghost(h: Hwnd) -> bool {
    h.class_name() == "Ghost"
        && h.process_id().is_some_and(|p| {
            // Not everybody may ask about Windows' window manager.
            process::image_path(p).is_ok_and(|e| e.to_lowercase().ends_with(r"\dwm.exe"))
                || process::image_path(p).is_err()
        })
}

/// Which of the windows that don't answer a ghost stands for: the one whose title its own
/// begins with, the longest of them; of several the one in the same place. (Pure; unit
/// tested.)
fn haunts<W: Copy>(
    title: &str,
    at: Option<PxRect>,
    hung: &[(W, String, Option<PxRect>)],
) -> Option<W> {
    let fits = hung
        .iter()
        .filter(|(_, t, _)| !t.is_empty() && title.starts_with(t.as_str()));
    let best = fits.max_by_key(|(_, t, r)| (t.len(), at.is_some() && *r == at));
    best.map(|b| b.0)
}

/// The process a window is of, as people see it: that of a program that doesn't answer for the
/// window Windows shows in place of its own ([`behind`]), and never Windows' window manager.
pub fn program_of(h: Hwnd) -> Option<u32> {
    match is_ghost(h) {
        true => behind(h)?.process_id(),
        false => h.process_id(),
    }
}

/// What is left of `area` once `cover` is taken out of it.
fn without(area: Vec<PxRect>, cover: PxRect) -> Vec<PxRect> {
    let mut left = Vec::with_capacity(area.len());
    for a in area {
        let c = PxRect {
            left: a.left.max(cover.left),
            top: a.top.max(cover.top),
            right: a.right.min(cover.right),
            bottom: a.bottom.min(cover.bottom),
        };
        if c.width() <= 0 || c.height() <= 0 {
            left.push(a);
            continue;
        }
        let parts = [
            PxRect { bottom: c.top, ..a },
            PxRect { top: c.bottom, ..a },
            PxRect {
                right: c.left,
                top: c.top,
                bottom: c.bottom,
                ..a
            },
            PxRect {
                left: c.right,
                top: c.top,
                bottom: c.bottom,
                ..a
            },
        ];
        left.extend(
            parts
                .into_iter()
                .filter(|p| p.width() > 0 && p.height() > 0),
        );
    }
    left
}

/// Whether other programs' windows in front of `win` cover all of `area` (virtual-screen
/// pixels). Translucent windows, and those `see_through` says, hide nothing.
pub fn covered(win: Hwnd, area: PxRect, see_through: impl Fn(Hwnd) -> bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_LAYERED, WS_EX_TRANSPARENT};
    let mut left = vec![area];
    for h in enumerate() {
        if h == win {
            break;
        }
        // SAFETY: stale handles return 0.
        let ex = unsafe { GetWindowLongPtrW(h.raw(), GWL_EXSTYLE) } as u32;
        if ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0
            || !h.is_visible()
            || h.is_minimized()
            || dwm::is_cloaked(h)
            || h.process_id() == Some(process::current_pid())
            || see_through(h)
        {
            continue;
        }
        if let Some(r) = dwm::frame_bounds(h).or_else(|| h.rect()) {
            left = without(left, r);
            if left.is_empty() {
                return true;
            }
        }
    }
    false
}

/// [`covered`] for several windows of this program at once, which takes no longer than for one.
pub fn covered_each(wins: &[(Hwnd, PxRect)], see_through: impl Fn(Hwnd) -> bool) -> Vec<bool> {
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_LAYERED, WS_EX_TRANSPARENT};
    let mut left: Vec<Vec<PxRect>> = wins.iter().map(|w| vec![w.1]).collect();
    let mut met = vec![false; wins.len()];
    for h in enumerate() {
        if met.iter().all(|m| *m) {
            break;
        }
        if let Some(i) = wins.iter().position(|w| w.0 == h) {
            met[i] = true;
            continue;
        }
        if !h.is_visible() || h.is_minimized() {
            continue;
        }
        // SAFETY: stale handles return 0.
        let ex = unsafe { GetWindowLongPtrW(h.raw(), GWL_EXSTYLE) } as u32;
        if ex & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0
            || h.process_id() == Some(process::current_pid())
            || dwm::is_cloaked(h)
            || see_through(h)
        {
            continue;
        }
        if let Some(r) = dwm::frame_bounds(h).or_else(|| h.rect()) {
            for (l, met) in left.iter_mut().zip(&met) {
                if !met {
                    *l = without(core::mem::take(l), r);
                }
            }
        }
    }
    left.iter().map(Vec::is_empty).collect()
}

/// Posts a message to every window of CrowShell's, in this process and the others.
pub fn tell_crowshell(id: u32) {
    for h in enumerate() {
        if h.class_name().starts_with("CrowShell.") {
            h.post(id, 0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ghost_stands_for_the_window_that_does_not_answer() {
        let at = |x| {
            Some(PxRect {
                left: x,
                top: 0,
                right: x + 100,
                bottom: 100,
            })
        };
        let hung = [
            (1, "Game".to_string(), at(0)),
            (2, "Game 2".to_string(), at(0)),
            (3, "Game 2".to_string(), at(50)),
            (4, String::new(), at(70)),
        ];
        let of = |t: &str, r| haunts(t, r, &hung);
        assert_eq!(of("Game (Not Responding)", at(0)), Some(1));
        assert_eq!(of("Game 2 (Keine R\u{fc}ckmeldung)", at(50)), Some(3));
        assert_eq!(of("Game 2 (Not Responding)", at(0)), Some(2));
        assert_eq!(of("Other (Not Responding)", at(70)), None);
        assert_eq!(haunts::<u8>("Game", None, &[]), None);
    }

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> PxRect {
        PxRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn covers_add_up() {
        let a = vec![r(0, 0, 100, 100)];
        let half = without(a.clone(), r(-10, -10, 60, 200));
        assert_eq!(half, vec![r(60, 0, 100, 100)]);
        assert!(without(half, r(60, 0, 100, 100)).is_empty());
        assert_eq!(without(a.clone(), r(200, 0, 300, 100)), a);
        // A hole in the middle leaves four sides.
        let ring = without(a, r(40, 40, 60, 60));
        let area: i32 = ring.iter().map(|p| p.width() * p.height()).sum();
        assert_eq!((ring.len(), area), (4, 100 * 100 - 20 * 20));
    }
}
