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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::{Msg, Window, WindowClass, WindowHandler, WindowOptions};

    type Heard = Rc<RefCell<Vec<Msg>>>;

    struct Ear(Heard);

    impl WindowHandler for Ear {
        fn on_message(&mut self, _: Win, m: Msg) -> Option<isize> {
            self.0.borrow_mut().push(m);
            None
        }
    }

    /// A window flashes on a desktop of its own, which is never shown.
    #[test]
    #[ignore = "makes a desktop of its own (never seen)"]
    fn a_flash_is_heard() {
        use windows::Win32::Foundation::GENERIC_ALL;
        use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
        use windows::Win32::UI::WindowsAndMessaging::{
            FLASHW_TRAY, FLASHWINFO, FlashWindowEx, SW_SHOWNOACTIVATE, ShowWindow,
        };
        let there = std::thread::spawn(|| {
            // SAFETY: a desktop of our own, used by this thread only.
            unsafe {
                let name = w!("CrowShell.Flash");
                let desk =
                    CreateDesktopW(name, None, None, Default::default(), GENERIC_ALL.0, None);
                SetThreadDesktop(desk.unwrap()).unwrap();
            }
            let heard = Heard::default();
            let class = WindowClass::register("CrowShell.FlashTest").unwrap();
            let make = |heard: &Heard| {
                let opts = WindowOptions {
                    title: "test".into(),
                    kind: Default::default(),
                    width_dips: 100.0,
                    height_dips: 100.0,
                    no_redirection_bitmap: false,
                };
                Window::create(&class, &opts, Box::new(Ear(heard.clone()))).unwrap()
            };
            let ear = make(&heard);
            let app = make(&Heard::default());
            let h = app.win().hwnd();
            let hook = ShellHook::register(ear.win(), true).unwrap();
            assert!(hook.is_taskman());
            // SAFETY: our own window, on a desktop nobody sees; a complete structure.
            unsafe {
                let _ = ShowWindow(h.raw(), SW_SHOWNOACTIVATE);
                let _ = FlashWindowEx(&FLASHWINFO {
                    cbSize: size_of::<FLASHWINFO>() as u32,
                    hwnd: h.raw(),
                    dwFlags: FLASHW_TRAY,
                    uCount: 2,
                    dwTimeout: 50,
                });
            }
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                assert!(crate::msg::handle_waiting().is_none());
            }
            let flashes = heard.borrow().iter().find_map(|m| hook.flashes(m));
            assert_eq!(flashes, Some(h));
        });
        there.join().unwrap();
    }
}
