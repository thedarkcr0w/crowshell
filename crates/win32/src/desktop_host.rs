//! The windows Explorer's desktop is made of, for when Explorer is not there: a `Progman`
//! window over every display, below everything, with a `SHELLDLL_DefView` and a `WorkerW`
//! child. Live wallpaper apps (Wallpaper Engine, Lively) look for exactly these and put
//! their own window into the `WorkerW`; without them they show nothing.
//!
//! What is in them is nothing: no surface of their own (`WS_EX_NOREDIRECTIONBITMAP`, as
//! Explorer's since Windows 11 24H2), so an ordinary wallpaper window below shows through
//! until a wallpaper app puts something in front of it.
//!
//! The classes' names and the message `0x052C` (which asks for the `WorkerW`; here it is
//! always there) are conventions of Explorer's that such apps rely on, not documented API.
//! Nothing here calls anything undocumented.
//!
//! The windows live on a thread of their own: a wallpaper app's window becomes a child of
//! ours, which ties the two threads' input together, and that thread must not be one that
//! has anything else to do.

use std::sync::mpsc::channel;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, HWND_BOTTOM, MA_NOACTIVATE, MSG, PostQuitMessage, RegisterClassExW,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE,
    SWP_NOZORDER, SetWindowPos, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WINDOWPOS, WM_APP,
    WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_PAINT,
    WM_SYSCOMMAND, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::Hwnd;

/// Ends the host (from [`Host`]'s drop).
const QUIT: u32 = WM_APP + 1;

/// `Progman`, once it is in its place at the bottom: from then on its place in the z-order
/// is fixed. Activating it (its thread shares input with the wallpaper app's) would otherwise
/// bring it up over the icons.
static PLACED: core::sync::atomic::AtomicIsize = core::sync::atomic::AtomicIsize::new(0);

/// Running desktop windows. Dropping it removes them.
pub struct Host {
    progman: Hwnd,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    pub fn start() -> crate::Result<Self> {
        let (tx, rx) = channel();
        let thread = std::thread::Builder::new()
            .name("desktop-host".into())
            .spawn(move || {
                let made = create();
                let ok = made.is_ok();
                let _ = tx.send(made.map(|h| h.0 as isize));
                if ok {
                    let mut m = MSG::default();
                    // SAFETY: a standard message loop for this thread's windows.
                    unsafe {
                        while GetMessageW(&mut m, None, 0, 0).as_bool() {
                            let _ = TranslateMessage(&m);
                            DispatchMessageW(&m);
                        }
                    }
                }
            })
            .map_err(|_| crate::Error::empty())?;
        let progman = rx.recv().map_err(|_| crate::Error::empty())??;
        Ok(Self {
            progman: Hwnd::from_raw(HWND(progman as *mut _)),
            thread: Some(thread),
        })
    }

    /// The bottom window; the desktop's icons go right above it.
    pub fn window(&self) -> Hwnd {
        self.progman
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.progman.post(QUIT, 0, 0);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Every display together: left, top, width, height.
fn virtual_screen() -> (i32, i32, i32, i32) {
    // SAFETY: plain queries.
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

fn create() -> crate::Result<HWND> {
    // SAFETY: a null module name returns the handle of the current executable.
    let instance = unsafe { GetModuleHandleW(PCWSTR::null())? }.into();
    for class in [w!("Progman"), w!("SHELLDLL_DefView"), w!("WorkerW")] {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        // SAFETY: an initialized class with static strings. A second registration in this
        // process fails, and the first one is used.
        unsafe { RegisterClassExW(&wc) };
    }
    let (x, y, cx, cy) = virtual_screen();
    let child = WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN;
    let make = |ex: WINDOW_EX_STYLE,
                class: PCWSTR,
                title: PCWSTR,
                style: WINDOW_STYLE,
                (x, y, cx, cy): (i32, i32, i32, i32),
                parent: Option<HWND>| {
        // SAFETY: classes registered above, static strings; no creation parameter.
        unsafe {
            CreateWindowExW(
                ex,
                class,
                title,
                style,
                x,
                y,
                cx,
                cy,
                parent,
                None,
                Some(instance),
                None,
            )
        }
    };
    let progman = make(
        WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
        w!("Progman"),
        w!("Program Manager"),
        WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
        (x, y, cx, cy),
        None,
    )?;
    // The first child is the top one: the icons' view (empty; CrowShell's icons have a window
    // of their own), then the wallpaper's place.
    make(
        WINDOW_EX_STYLE(0),
        w!("SHELLDLL_DefView"),
        PCWSTR::null(),
        child,
        (0, 0, 0, 0),
        Some(progman),
    )?;
    let worker = make(
        WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
        w!("WorkerW"),
        PCWSTR::null(),
        child,
        (0, 0, cx, cy),
        Some(progman),
    )?;
    // SAFETY: our own windows; position and z-order only.
    unsafe {
        let _ = SetWindowPos(worker, Some(HWND_BOTTOM), 0, 0, cx, cy, SWP_NOACTIVATE);
        let _ = SetWindowPos(
            progman,
            Some(HWND_BOTTOM),
            x,
            y,
            cx,
            cy,
            SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW,
        );
    }
    PLACED.store(progman.0 as isize, core::sync::atomic::Ordering::SeqCst);
    Ok(progman)
}

/// Fits `Progman` and its `WorkerW` to the displays.
fn fit(progman: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let (x, y, cx, cy) = virtual_screen();
    // SAFETY: our own windows; size and position only.
    unsafe {
        let _ = SetWindowPos(progman, None, x, y, cx, cy, SWP_NOACTIVATE | SWP_NOZORDER);
        if let Ok(worker) = FindWindowExW(Some(progman), None, w!("WorkerW"), PCWSTR::null()) {
            let _ = SetWindowPos(worker, None, 0, 0, cx, cy, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: paired calls with a struct that outlives both.
            unsafe {
                BeginPaint(h, &mut ps);
                let _ = EndPaint(h, &ps);
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGING
            if h.0 as isize == PLACED.load(core::sync::atomic::Ordering::SeqCst) =>
        {
            // SAFETY: for this message lparam points to the WINDOWPOS of the change, which
            // the window may modify before it happens (documented).
            unsafe {
                if let Some(p) = (lp.0 as *mut WINDOWPOS).as_mut() {
                    p.flags |= SWP_NOZORDER;
                }
                DefWindowProcW(h, msg, wp, lp)
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // Not closed by keys or by other apps.
        WM_CLOSE | WM_SYSCOMMAND => LRESULT(0),
        WM_DISPLAYCHANGE => {
            if Hwnd::from_raw(h).class_name() == "Progman" {
                fit(h);
            }
            LRESULT(0)
        }
        QUIT => {
            // SAFETY: our own window, on its thread.
            let _ = unsafe { DestroyWindow(h) };
            LRESULT(0)
        }
        WM_DESTROY => {
            if Hwnd::from_raw(h).class_name() == "Progman" {
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
            }
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

/// Tells wallpaper apps (and every other app) that the desktop is new.
pub fn announce() {
    crate::trayhost::broadcast_taskbar_created();
}

/// Posts nothing but proves the message loop runs (tests).
#[cfg(test)]
fn poke(h: Hwnd) -> bool {
    h.post(WM_APP, 0, 0)
}

#[cfg(test)]
mod tests {
    /// Puts the desktop windows up for a moment (they show nothing).
    #[test]
    #[ignore = "adds windows to this machine's desktop"]
    fn host_starts_and_ends() {
        let host = super::Host::start().unwrap();
        let h = host.window();
        assert!(super::poke(h));
        assert_eq!(h.class_name(), "Progman");
        drop(host);
        assert!(!h.is_window());
    }
}
