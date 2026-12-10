//! Hearing that a window wants attention: `FlashWindowEx` (a message came, a download is
//! done) reaches shells as `HSHELL_FLASH`.
//!
//! `RegisterShellHookWindow` is documented, but Windows only sends these messages while the
//! desktop has a "taskman" window. Explorer's taskbar is one. Without Explorer somebody else
//! has to be it, which takes `SetTaskmanWindow`: it is exported from user32 and shell
//! replacements have used it since Windows 95, but Microsoft does not document it. So it is
//! called only when asked for (`taskman`), which the user does with a switch that is off.
//! (Tried on Windows 11 26200 on a desktop of its own: without it no message arrives, and no
//! WinEvent tells of a flash either.)
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registershellhookwindow>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-flashwindowex>

use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::{DeregisterShellHookWindow, RegisterShellHookWindow};
use windows::core::{BOOL, s, w};

use crate::{Hwnd, Win};

/// `HSHELL_REDRAW | HSHELL_HIGHBIT`.
const HSHELL_FLASH: usize = 0x8006;

/// A window registered for the shell's messages, until it is dropped.
pub struct ShellHook {
    win: Win,
    taskman: bool,
    msg: u32,
}

fn set_taskman(h: HWND) -> bool {
    // SAFETY: the function takes a window handle (or none) and returns a BOOL; user32 is
    // loaded in every process with windows.
    unsafe {
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else {
            return false;
        };
        let Some(f) = GetProcAddress(user32, s!("SetTaskmanWindow")) else {
            return false;
        };
        let f: unsafe extern "system" fn(HWND) -> BOOL = core::mem::transmute(f);
        f(h).as_bool()
    }
}

impl ShellHook {
    /// Registers `win`, a top-level window. `taskman`: also makes it the desktop's taskman
    /// window (undocumented; see above), which has to be given up before Explorer starts.
    pub fn register(win: Win, taskman: bool) -> crate::Result<Self> {
        let h = win.hwnd().raw();
        // SAFETY: our own window; undone on drop.
        if !unsafe { RegisterShellHookWindow(h) }.as_bool() {
            return Err(crate::Error::from_thread());
        }
        Ok(Self {
            win,
            taskman: taskman && set_taskman(h),
            msg: crate::msg::register("SHELLHOOK"),
        })
    }

    /// The window a message says is flashing.
    pub fn flashes(&self, m: &crate::Msg) -> Option<Hwnd> {
        (m.id == self.msg && self.msg != 0 && m.wparam == HSHELL_FLASH)
            .then(|| Hwnd::from_isize(m.lparam))
            .filter(|h| h.is_window())
    }

    /// Whether it is the taskman window, too.
    pub fn is_taskman(&self) -> bool {
        self.taskman
    }
}

impl Drop for ShellHook {
    fn drop(&mut self) {
        if self.taskman {
            set_taskman(HWND::default());
        }
        // SAFETY: our own window, registered above.
        let _ = unsafe { DeregisterShellHookWindow(self.win.hwnd().raw()) };
    }
}
