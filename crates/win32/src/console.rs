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

/// This program's command line as it was written.
/// <https://learn.microsoft.com/en-us/windows/win32/api/processenv/nf-processenv-getcommandlinew>
pub fn command_line() -> String {
    // SAFETY: the string is the process's own and lives as long as it.
    unsafe {
        let line = windows::Win32::System::Environment::GetCommandLineW();
        line.to_string().unwrap_or_default()
    }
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

/// What a console shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    /// (row, column)
    pub cursor: (usize, usize),
    /// Its rows, without the blanks at their ends.
    pub lines: Vec<String>,
}

/// What the console of a program shows, as the console itself has it: for comparing with what
/// we made of its output. This process leaves its own console for that one.
/// <https://learn.microsoft.com/en-us/windows/console/attachconsole>
/// <https://learn.microsoft.com/en-us/windows/console/readconsoleoutputcharacter>
pub fn screen_of(pid: u32) -> crate::Result<Screen> {
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, COORD, FreeConsole, GetConsoleScreenBufferInfo,
        ReadConsoleOutputCharacterW,
    };
    // SAFETY: plain calls on this process's console; the handle is closed once, and every
    // buffer outlives its call.
    unsafe {
        let _ = FreeConsole();
        AttachConsole(pid)?;
        let out = CreateFileW(
            windows::core::w!("CONOUT$"),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )?;
        let read = || {
            let mut i = CONSOLE_SCREEN_BUFFER_INFO::default();
            GetConsoleScreenBufferInfo(out, &mut i)?;
            let w = i.srWindow;
            let cols = (w.Right + 1 - w.Left).max(0) as usize;
            let mut s = Screen {
                cols,
                rows: (w.Bottom + 1 - w.Top).max(0) as usize,
                cursor: (
                    (i.dwCursorPosition.Y - w.Top).max(0) as usize,
                    (i.dwCursorPosition.X - w.Left).max(0) as usize,
                ),
                lines: Vec::new(),
            };
            for y in w.Top..=w.Bottom {
                let mut buf = vec![0u16; cols];
                let mut n = 0;
                ReadConsoleOutputCharacterW(out, &mut buf, COORD { X: w.Left, Y: y }, &mut n)?;
                let line = String::from_utf16_lossy(&buf[..n as usize]);
                s.lines.push(line.trim_end().to_string());
            }
            Ok(s)
        };
        let r = read();
        let _ = CloseHandle(out);
        let _ = FreeConsole();
        r
    }
}
