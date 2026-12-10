//! Application desktop toolbars (appbars): reserving a screen edge so maximized windows do not
//! cover the dock. Documented in "Using Application Desktop Toolbars" on Microsoft Learn
//! (`SHAppBarMessage`, `APPBARDATA`).
//!
//! While Explorer runs, Explorer is the appbar server and stacks our band next to its own
//! taskbar. Without Explorer, CrowShell must be that server (review B2); that is not this
//! module.

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_ACTIVATE, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE,
    ABM_SETPOS, ABM_WINDOWPOSCHANGED, ABN_FULLSCREENAPP, ABN_POSCHANGED, ABN_STATECHANGE,
    APPBARDATA, SHAppBarMessage,
};

use crate::{Msg, PxRect, Win};

/// A registered appbar. Dropping it unregisters (`ABM_REMOVE`), which gives the reserved
/// space back. Drop it in `WM_DESTROY`, while the window still exists.
pub struct AppBar {
    win: Win,
}

/// The edge of the screen an appbar is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Bottom,
    Top,
    Left,
    Right,
}

/// What an appbar callback message means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Notification {
    /// Another appbar or the taskbar changed; query and set the position again.
    PosChanged,
    /// A fullscreen window opened (`true`) or the last one closed (`false`).
    FullScreen(bool),
    StateChange,
    Other,
}

impl AppBar {
    /// Registers `win` as an appbar. Notifications arrive as `callback_msg`; decode them
    /// with [`decode`].
    pub fn register(win: Win, callback_msg: u32) -> crate::Result<Self> {
        let mut d = data(win);
        d.uCallbackMessage = callback_msg;
        // SAFETY: `d` is fully initialized and outlives the call.
        if unsafe { SHAppBarMessage(ABM_NEW, &mut d) } == 0 {
            return Err(crate::Error::new(
                E_FAIL,
                "ABM_NEW refused the registration",
            ));
        }
        Ok(Self { win })
    }

    /// The band the system would grant for `thickness` pixels on a side of `monitor`,
    /// without changing anything.
    pub fn query(&self, side: Side, monitor: PxRect, thickness: i32) -> PxRect {
        let mut d = request(self.win, side, monitor, thickness);
        // SAFETY: as above.
        crate::trayhost::aside(|| unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut d) });
        fit(&mut d.rc, side, thickness);
        PxRect::from(d.rc)
    }

    /// Reserves `thickness` pixels on a side of `monitor`, beside any band the system
    /// already reserved there (such as the taskbar). Returns the granted band; move the
    /// window inside it.
    pub fn reserve(&self, side: Side, monitor: PxRect, thickness: i32) -> PxRect {
        let mut d = request(self.win, side, monitor, thickness);
        // SAFETY: as above. QUERYPOS adjusts `rc` for other appbars; SETPOS reserves it.
        crate::trayhost::aside(|| unsafe {
            SHAppBarMessage(ABM_QUERYPOS, &mut d);
            fit(&mut d.rc, side, thickness);
            SHAppBarMessage(ABM_SETPOS, &mut d);
        });
        PxRect::from(d.rc)
    }

    /// Call on `WM_ACTIVATE`, as the appbar documentation requires.
    pub fn activate(&self) {
        let mut d = data(self.win);
        // SAFETY: as above.
        unsafe { SHAppBarMessage(ABM_ACTIVATE, &mut d) };
    }

    /// Call on `WM_WINDOWPOSCHANGED`, as the appbar documentation requires.
    pub fn window_pos_changed(&self) {
        let mut d = data(self.win);
        // SAFETY: as above.
        unsafe { SHAppBarMessage(ABM_WINDOWPOSCHANGED, &mut d) };
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        let mut d = data(self.win);
        // SAFETY: as above. Removing an unknown appbar is harmless.
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut d) };
    }
}

/// Decodes an appbar callback message (`wparam` is the `ABN_*` code).
pub fn decode(m: &Msg) -> Notification {
    match m.wparam as u32 {
        ABN_POSCHANGED => Notification::PosChanged,
        ABN_FULLSCREENAPP => Notification::FullScreen(m.lparam != 0),
        ABN_STATECHANGE => Notification::StateChange,
        _ => Notification::Other,
    }
}

fn data(win: Win) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: win.hwnd().raw(),
        ..Default::default()
    }
}

fn request(win: Win, side: Side, monitor: PxRect, thickness: i32) -> APPBARDATA {
    let mut d = data(win);
    d.uEdge = match side {
        Side::Bottom => ABE_BOTTOM,
        Side::Top => ABE_TOP,
        Side::Left => ABE_LEFT,
        Side::Right => ABE_RIGHT,
    };
    d.rc = RECT {
        left: monitor.left,
        top: monitor.top,
        right: monitor.right,
        bottom: monitor.bottom,
    };
    fit(&mut d.rc, side, thickness);
    d
}

/// Makes `rc` as thick as asked, from the side the system put it on.
fn fit(rc: &mut RECT, side: Side, thickness: i32) {
    match side {
        Side::Bottom => rc.top = rc.bottom - thickness,
        Side::Top => rc.bottom = rc.top + thickness,
        Side::Left => rc.right = rc.left + thickness,
        Side::Right => rc.left = rc.right - thickness,
    }
}
