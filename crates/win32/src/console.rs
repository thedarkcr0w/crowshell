//! Console attachment for Windows-subsystem binaries, and turning Ctrl+C or a closed console
//! into an orderly `WM_CLOSE`, so cleanup (such as removing an appbar) runs.

use core::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, SetConsoleCtrlHandler,
};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW, WM_CLOSE};
use windows::core::BOOL;

use crate::Win;

/// Attaches to the console of the process that started us (a terminal), so `eprintln!`
/// output is visible there. Returns false when started without one (for example from
/// Explorer); output is then discarded.
pub fn attach_parent() -> bool {
    // SAFETY: no pointers.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_ok()
}

static CLOSE_TARGET: AtomicIsize = AtomicIsize::new(0);

/// On Ctrl+C, Ctrl+Break or console close, posts `WM_CLOSE` to `win` and waits up to 3 s for
/// it to be destroyed before letting the process end.
pub fn close_on_ctrl(win: Win) -> crate::Result<()> {
    CLOSE_TARGET.store(win.hwnd().raw().0 as isize, Ordering::SeqCst);
    // SAFETY: `handler` is a valid `extern "system"` routine that lives for the whole program.
    unsafe { SetConsoleCtrlHandler(Some(handler), true) }
}

unsafe extern "system" fn handler(_ctrl: u32) -> BOOL {
    let raw = CLOSE_TARGET.load(Ordering::SeqCst);
    if raw == 0 {
        return BOOL::from(false);
    }
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    // SAFETY: runs on a system thread. PostMessageW and IsWindow accept any handle value and
    // validate it; no Rust state is touched besides the atomic above.
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        for _ in 0..150 {
            if !IsWindow(Some(hwnd)).as_bool() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    BOOL::from(true)
}

/// Turns on VT sequence processing (colors, cursor moves) for this console's output, so a
/// console program can print styled text in conhost too. Returns false without a console.
/// <https://learn.microsoft.com/en-us/windows/console/console-virtual-terminal-sequences>
pub fn enable_vt() -> bool {
    use windows::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
        GetStdHandle, STD_OUTPUT_HANDLE, SetConsoleMode,
    };
    // SAFETY: plain queries on our own standard output handle; `mode` outlives the call.
    unsafe {
        let Ok(h) = GetStdHandle(STD_OUTPUT_HANDLE) else {
            return false;
        };
        let mut mode = CONSOLE_MODE::default();
        if GetConsoleMode(h, &mut mode).is_err() {
            return false;
        }
        SetConsoleMode(
            h,
            mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        )
        .is_ok()
    }
}
