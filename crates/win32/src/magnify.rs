//! Making the screen larger and changing its colors (the Magnification API): what
//! CrowShell's Magnifier is made of.
//!
//! A [`Magnifier`] has a thread of its own, which follows the pointer: the whole screen is
//! enlarged around it (`MagSetFullscreenTransform`), or a lens goes with it (a magnifier
//! control in a click-through window). The mouse is heard through raw input, so the thread
//! sleeps while nothing moves; a lens is drawn again thirty times a second, as what is below
//! it may have changed. With nothing enlarged, and only colors changed
//! (`MagSetFullscreenColorEffect`), it does nothing at all.
//!
//! Everything goes back when it is dropped, or when [`reset`] is called (from a panic hook:
//! the documentation does not say what becomes of the screen when the process ends on its
//! own).
//!
//! Known gaps: touch and pen hit what was there before it was enlarged
//! (`MagSetInputTransform` needs a signed program with UIAccess); the lens is a window of its
//! own and can't be over the lock screen or a UAC question; of text cursors, only the ones
//! Windows draws are followed.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/winauto/magapi/magapi-intro>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/magnification/nf-magnification-magsetfullscreentransform>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/magnification/nf-magnification-magsetfullscreencoloreffect>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerrawinputdevices>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getguithreadinfo>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/nf-dwmapi-dwmflush>

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateEllipticRgn, CreateRoundRectRgn, CreateSolidBrush, HRGN, InvalidateRect,
    SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::{
    RAWINPUTDEVICE, RIDEV_INPUTSINK, RIDEV_REMOVE, RegisterRawInputDevices,
};
use windows::Win32::UI::Magnification::{
    MAGCOLOREFFECT, MAGTRANSFORM, MagInitialize, MagSetColorEffect, MagSetFullscreenColorEffect,
    MagSetFullscreenTransform, MagSetWindowSource, MagSetWindowTransform, MagUninitialize,
    WC_MAGNIFIER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_LOCATIONCHANGE,
    GUITHREADINFO, GetCursorPos, GetGUIThreadInfo, HWND_MESSAGE, HWND_TOPMOST, LWA_ALPHA, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, OBJID_CARET, PM_REMOVE, PeekMessageW,
    PostThreadMessageW, QS_ALLINPUT, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WINDOW_STYLE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_INPUT, WM_QUIT, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::{Hwnd, PxRect};

// --- Telling the Magnifier that runs --------------------------------------------------------

/// The window class of the process that magnifies.
pub const CLASS: &str = "CrowShell.Magnifier.Engine";
/// The registered message it takes ([`Command`] in `wparam`).
pub const MESSAGE: &str = "CrowShell.Magnifier";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    /// Larger (and on), smaller.
    In,
    Out,
    /// Not enlarged any more.
    Off,
    /// The settings changed.
    Reload,
    /// Say how it is.
    Ask,
}

impl Command {
    pub fn from_wparam(w: usize) -> Option<Self> {
        [
            Command::In,
            Command::Out,
            Command::Off,
            Command::Reload,
            Command::Ask,
        ]
        .into_iter()
        .find(|c| *c as usize == w)
    }
}

/// CrowShell's Magnifier runs (something is enlarged, or colors are changed).
pub fn running() -> bool {
    Hwnd::find_by_class(CLASS).is_some()
}

/// Tells it; false when there is none. Does not wait.
pub fn tell(c: Command) -> bool {
    Hwnd::find_by_class(CLASS).is_some_and(|h| h.post(crate::msg::register(MESSAGE), c as usize, 0))
}

// --- What it does ---------------------------------------------------------------------------

/// What becomes of colors: `out[j]` is the sum of `in[i] * m[i * 5 + j]`, for red, green,
/// blue, alpha and 1.
pub type Colors = [f32; 25];

/// Colors as they are.
pub const PLAIN: Colors = [
    1.0, 0.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 0.0, 1.0,
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Lens {
    /// Pixels.
    pub width: i32,
    pub height: i32,
    pub round: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    /// 1: as it is.
    pub zoom: f32,
    /// A lens instead of the whole screen.
    pub lens: Option<Lens>,
    /// The pointer is kept in the middle; otherwise it is where it would be, and the edges of
    /// the screen are reached by going there.
    pub centered: bool,
    /// Where one types is shown too.
    pub typing: bool,
    /// Glides from one size to the next.
    pub smooth: bool,
    /// The colors of the whole screen, and of the lens.
    pub screen: Colors,
    pub through: Colors,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            lens: None,
            centered: false,
            typing: false,
            smooth: true,
            screen: PLAIN,
            through: PLAIN,
        }
    }
}

/// The most it enlarges.
pub const MOST: f32 = 16.0;

/// Where the enlarged view starts, so that `p` is seen: where it is now, or (`middle`) as
/// near to the middle of its display as the display's edges allow.
fn offset(p: (i32, i32), zoom: f32, middle: Option<PxRect>) -> (i32, i32) {
    let one = |p: i32, edges: Option<(i32, i32)>| {
        let part = 1.0 / f64::from(zoom.max(1.0));
        let o = match edges {
            None => f64::from(p) * (1.0 - part),
            Some((a, b)) => {
                let (a, b) = (f64::from(a), f64::from(b));
                (f64::from(p) - (a + b) / 2.0 * part).clamp(a - a * part, b - b * part)
            }
        };
        o.round() as i32
    };
    (
        one(p.0, middle.map(|m| (m.left, m.right))),
        one(p.1, middle.map(|m| (m.top, m.bottom))),
    )
}

/// The next step of gliding from one size to another, `dt` later.
fn glide(now: f32, to: f32, dt: Duration) -> f32 {
    let part = 1.0 - (-dt.as_secs_f32() / 0.055).exp();
    let next = now * (to / now).powf(part);
    if (next / to - 1.0).abs() < 0.004 {
        to
    } else {
        next
    }
}

/// Puts the screen back as it is, in whatever state this process left it. Safe to call from
/// a panic hook.
pub fn reset() {
    // SAFETY: plain values; without MagInitialize the calls fail harmlessly.
    unsafe {
        let _ = MagSetFullscreenTransform(1.0, 0, 0);
        let _ = MagSetFullscreenColorEffect(&MAGCOLOREFFECT { transform: PLAIN });
    }
}

/// [`reset`] for a process that does not magnify: after another one crashed.
pub fn restore() {
    // SAFETY: plain calls, paired.
    unsafe {
        if MagInitialize().as_bool() {
            reset();
            let _ = MagUninitialize();
        }
    }
}

/// The running magnifier. Dropping it puts everything back.
pub struct Magnifier {
    tx: Sender<Look>,
    tid: u32,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Magnifier {
    pub fn start(look: Look) -> crate::Result<Self> {
        let (tx, rx) = channel();
        let (ready, started) = channel();
        let thread = std::thread::Builder::new()
            .name("magnifier".into())
            .spawn(move || run(look, &rx, &ready))
            .map_err(|_| crate::Error::from_thread())?;
        match started.recv() {
            Ok(Ok(tid)) => Ok(Self {
                tx,
                tid,
                thread: Some(thread),
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(crate::Error::empty()),
        }
    }

    pub fn set(&self, look: Look) {
        let _ = self.tx.send(look);
        self.post(WAKE);
    }

    fn post(&self, msg: u32) {
        // SAFETY: a plain message to our own thread.
        let _ = unsafe { PostThreadMessageW(self.tid, msg, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Magnifier {
    fn drop(&mut self) {
        let Some(t) = self.thread.take() else { return };
        // Until it hears of it: a message can be lost (its queue is full), and the screen must
        // not stay enlarged.
        while !t.is_finished() {
            self.post(WM_QUIT);
            for _ in 0..50 {
                if t.is_finished() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        let _ = t.join();
    }
}

const WAKE: u32 = WM_APP + 1;
/// A text cursor moved somewhere.
static TYPED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn plain(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: default processing with the original arguments.
    unsafe { DefWindowProcW(h, m, w, l) }
}

unsafe extern "system" fn moved(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_CARET.0 {
        TYPED.store(true, Ordering::Relaxed);
    }
}

struct Engine {
    /// A message-only window: raw input has to go to one.
    ear: HWND,
    look: Look,
    /// The size shown now, on the way to `look.zoom`.
    zoom: f32,
    last: Instant,
    listening: bool,
    hook: Option<HWINEVENTHOOK>,
    lens: Option<Glass>,
    /// Where the typing is, until the mouse moves.
    caret: Option<(i32, i32)>,
    mouse: (i32, i32),
    /// A frame has to be drawn.
    due: bool,
}

/// The lens: its window, and the control in it that shows what is enlarged.
struct Glass {
    host: HWND,
    control: HWND,
    shape: Lens,
    zoom: f32,
    colors: Colors,
}

impl Drop for Glass {
    fn drop(&mut self) {
        // SAFETY: our own window of this thread; its child goes with it.
        let _ = unsafe { DestroyWindow(self.host) };
    }
}

/// How wide the rim of the lens is.
const RIM: i32 = 3;

impl Glass {
    fn new(shape: Lens) -> crate::Result<Self> {
        const CLASS: PCWSTR = w!("CrowShell.Magnifier.Lens");
        // SAFETY: plain class registration (again is an error that does not matter) and two
        // windows of this thread's; the class keeps its brush for good; SetWindowRgn takes
        // the regions over.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(plain),
                hInstance: instance.into(),
                hbrBackground: CreateSolidBrush(COLORREF(0x00F0_F0F0)),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let (w, h) = (shape.width, shape.height);
            let host = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW,
                CLASS,
                w!("Magnifier"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                w,
                h,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            let made = (|| {
                SetLayeredWindowAttributes(host, COLORREF(0), 255, LWA_ALPHA)?;
                let (iw, ih) = (w - 2 * RIM, h - 2 * RIM);
                let control = CreateWindowExW(
                    Default::default(),
                    WC_MAGNIFIER,
                    w!("Lens"),
                    WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0),
                    RIM,
                    RIM,
                    iw,
                    ih,
                    Some(host),
                    None,
                    Some(instance.into()),
                    None,
                )?;
                SetWindowRgn(host, Some(region(shape.round, w, h)), false);
                SetWindowRgn(control, Some(region(shape.round, iw, ih)), false);
                Ok(control)
            })();
            match made {
                Ok(control) => Ok(Self {
                    host,
                    control,
                    shape,
                    zoom: 0.0,
                    colors: PLAIN,
                }),
                Err(e) => {
                    let _ = DestroyWindow(host);
                    Err(e)
                }
            }
        }
    }

    fn show(&mut self, p: (i32, i32), zoom: f32, colors: &Colors) {
        let (w, h) = (self.shape.width, self.shape.height);
        // SAFETY: our own windows; the structures outlive the calls.
        unsafe {
            if zoom != self.zoom {
                self.zoom = zoom;
                let mut t = MAGTRANSFORM {
                    v: [zoom, 0.0, 0.0, 0.0, zoom, 0.0, 0.0, 0.0, 1.0],
                };
                let _ = MagSetWindowTransform(self.control, &mut t);
            }
            if *colors != self.colors {
                self.colors = *colors;
                let mut e = MAGCOLOREFFECT { transform: *colors };
                let _ = MagSetColorEffect(self.control, &mut e);
            }
            let part = |v: i32| ((v - 2 * RIM) as f32 / zoom).round() as i32;
            let (sw, sh) = (part(w), part(h));
            let source = RECT {
                left: p.0 - sw / 2,
                top: p.1 - sh / 2,
                right: p.0 - sw / 2 + sw,
                bottom: p.1 - sh / 2 + sh,
            };
            let _ = MagSetWindowSource(self.control, source);
            let _ = SetWindowPos(
                self.host,
                Some(HWND_TOPMOST),
                p.0 - w / 2,
                p.1 - h / 2,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(self.control), None, true);
        }
    }

    fn hide(&self) {
        // SAFETY: our own window.
        let _ = unsafe { ShowWindow(self.host, SW_HIDE) };
    }
}

fn region(round: bool, w: i32, h: i32) -> HRGN {
    // SAFETY: plain values; the caller gives the region away.
    unsafe {
        if round {
            CreateEllipticRgn(0, 0, w + 1, h + 1)
        } else {
            CreateRoundRectRgn(0, 0, w + 1, h + 1, 28, 28)
        }
    }
}

fn run(look: Look, rx: &Receiver<Look>, ready: &Sender<crate::Result<u32>>) {
    let mut msg = MSG::default();
    // SAFETY: creates the thread's message queue before its id is given away; a message-only
    // window of a class of ours.
    let ear = unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, Default::default());
        if !MagInitialize().as_bool() {
            let _ = ready.send(Err(crate::Error::from_thread()));
            return;
        }
        ear()
    };
    let ear = match ear {
        Ok(h) => h,
        Err(e) => {
            // SAFETY: paired with MagInitialize.
            let _ = unsafe { MagUninitialize() };
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut e = Engine {
        ear,
        look: Look::default(),
        zoom: 1.0,
        last: Instant::now(),
        listening: false,
        hook: None,
        lens: None,
        caret: None,
        mouse: cursor(),
        due: false,
    };
    // SAFETY: plain query.
    let _ = ready.send(Ok(unsafe {
        windows::Win32::System::Threading::GetCurrentThreadId()
    }));
    e.become_(look);
    'life: loop {
        // SAFETY: a standard message loop over this thread's windows.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                match msg.message {
                    WM_QUIT => break 'life,
                    WM_INPUT => e.wake(),
                    _ => {}
                }
                DispatchMessageW(&msg);
            }
        }
        while let Ok(look) = rx.try_recv() {
            e.become_(look);
        }
        if TYPED.swap(false, Ordering::Relaxed) {
            e.typed();
        }
        if e.due {
            let t = Instant::now();
            e.frame();
            // Together with the screen, but not faster than 250 times a second (nothing is
            // waited for while the display is off).
            // SAFETY: waits for the window manager's next frame, on this thread of ours.
            let _ = unsafe { DwmFlush() };
            if let Some(d) = Duration::from_millis(4).checked_sub(t.elapsed()) {
                std::thread::sleep(d);
            }
            continue;
        }
        // Something below the lens may have changed.
        let wait = if e.lens_out() { 33 } else { u32::MAX };
        // SAFETY: waits for messages only.
        unsafe { MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        if e.lens_out() {
            e.wake();
        }
    }
    e.become_(Look {
        smooth: false,
        ..Default::default()
    });
    e.frame();
    reset();
    e.lens = None;
    // SAFETY: our own window; MagUninitialize is paired with MagInitialize.
    unsafe {
        let _ = DestroyWindow(ear);
        let _ = MagUninitialize();
    }
}

fn ear() -> crate::Result<HWND> {
    const CLASS: PCWSTR = w!("CrowShell.Magnifier.Ear");
    // SAFETY: plain class registration and a message-only window.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(plain),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            Default::default(),
            CLASS,
            w!(""),
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
    }
}

fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    // SAFETY: `p` outlives the call.
    let _ = unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

/// Where the text cursor of the window in front is, where Windows draws it.
fn text_cursor() -> Option<(i32, i32)> {
    let mut g = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure has its size set and outlives the calls; thread 0 is the one in
    // front.
    unsafe {
        GetGUIThreadInfo(0, &mut g).ok()?;
        if g.hwndCaret.is_invalid() || g.rcCaret.bottom <= g.rcCaret.top {
            return None;
        }
        let mut p = POINT {
            x: g.rcCaret.left,
            y: (g.rcCaret.top + g.rcCaret.bottom) / 2,
        };
        ClientToScreen(g.hwndCaret, &mut p)
            .as_bool()
            .then_some((p.x, p.y))
    }
}

impl Engine {
    /// Something moved: the next frame is due now.
    fn wake(&mut self) {
        if !self.due {
            self.due = true;
            self.last = Instant::now();
        }
    }

    fn lens_out(&self) -> bool {
        self.look.lens.is_some() && self.zoom > 1.0
    }

    fn become_(&mut self, look: Look) {
        if look.screen != self.look.screen {
            let e = MAGCOLOREFFECT {
                transform: look.screen,
            };
            // SAFETY: `e` outlives the call.
            let _ = unsafe { MagSetFullscreenColorEffect(&e) };
        }
        if look.lens != self.look.lens {
            self.lens = None;
            if look.lens.is_some() {
                // SAFETY: plain values.
                let _ = unsafe { MagSetFullscreenTransform(1.0, 0, 0) };
            }
        }
        self.look = look;
        self.look.zoom = look.zoom.clamp(1.0, MOST);
        if !look.smooth {
            self.zoom = self.look.zoom;
        }
        let on = self.look.zoom > 1.0;
        self.listen(on);
        self.watch(on && look.typing);
        self.wake();
    }

    /// Hears the mouse move, wherever it is.
    fn listen(&mut self, on: bool) {
        if on == self.listening {
            return;
        }
        let mouse = RAWINPUTDEVICE {
            usUsagePage: 1, // generic desktop
            usUsage: 2,     // mouse
            dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
            hwndTarget: if on { self.ear } else { HWND::default() },
        };
        // SAFETY: one complete structure, its size passed.
        let ok = unsafe { RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32) };
        self.listening = on && ok.is_ok();
    }

    /// Hears text cursors move.
    fn watch(&mut self, on: bool) {
        if on == self.hook.is_some() {
            return;
        }
        match self.hook.take() {
            Some(h) => {
                // SAFETY: the hook was set by this thread and is unhooked once.
                let _ = unsafe { UnhookWinEvent(h) };
                self.caret = None;
            }
            None => {
                // SAFETY: an out-of-context hook with a static callback.
                let h = unsafe {
                    SetWinEventHook(
                        EVENT_OBJECT_LOCATIONCHANGE,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        None,
                        Some(moved),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                };
                self.hook = (!h.is_invalid()).then_some(h);
            }
        }
    }

    fn typed(&mut self) {
        if let Some(p) = text_cursor().filter(|p| self.caret != Some(*p)) {
            self.caret = Some(p);
            self.wake();
        }
    }

    fn frame(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).min(Duration::from_millis(50));
        self.last = now;
        self.due = false;
        if self.zoom != self.look.zoom {
            self.zoom = glide(self.zoom, self.look.zoom, dt.max(Duration::from_millis(4)));
            self.due = self.zoom != self.look.zoom;
        }
        let mouse = cursor();
        if mouse != self.mouse {
            self.mouse = mouse;
            self.caret = None;
        }
        match self.look.lens {
            Some(shape) => {
                if self.zoom <= 1.0 {
                    if let Some(l) = &self.lens {
                        l.hide();
                    }
                    return;
                }
                if self.lens.is_none() {
                    match Glass::new(shape) {
                        Ok(l) => self.lens = Some(l),
                        Err(e) => {
                            eprintln!("lens: {e}");
                            self.look.lens = None;
                            return;
                        }
                    }
                }
                if let Some(l) = &mut self.lens {
                    l.show(mouse, self.zoom, &self.look.through);
                }
            }
            None => {
                let p = self.caret.unwrap_or(mouse);
                let middle = (self.look.centered || self.caret.is_some())
                    .then(|| crate::monitor::containing(p.0, p.1))
                    .flatten()
                    .map(|m| m.monitor);
                let (x, y) = offset(p, self.zoom, middle);
                // SAFETY: plain values.
                let _ = unsafe { MagSetFullscreenTransform(self.zoom.max(1.0), x, y) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_follows_the_pointer() {
        // The pointer's place is where it would be: the corners show the corners.
        assert_eq!(offset((0, 0), 2.0, None), (0, 0));
        assert_eq!(offset((1920, 1080), 2.0, None), (960, 540));
        assert_eq!(offset((-1920, 100), 4.0, None), (-1440, 75));
        assert_eq!(offset((500, 500), 1.0, None), (0, 0));
        // In the middle, as far as the display's edges allow.
        let m = PxRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(offset((960, 540), 2.0, Some(m)), (480, 270));
        assert_eq!(offset((0, 1080), 2.0, Some(m)), (0, 540));
        // A display left of the main one.
        let l = PxRect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let (x, _) = offset((-960, 540), 2.0, Some(l));
        assert_eq!((-960 - x) * 2, -960); // seen in its middle
    }

    #[test]
    fn glides_there() {
        let mut z = 1.0;
        for _ in 0..40 {
            let next = glide(z, 4.0, Duration::from_millis(16));
            assert!(next >= z && next <= 4.0);
            z = next;
        }
        assert_eq!(z, 4.0);
        assert_eq!(glide(4.0, 4.0, Duration::from_millis(16)), 4.0);
    }

    /// Makes the windows the magnifier needs without showing any of them; the screen stays
    /// as it is.
    #[test]
    #[ignore]
    fn makes_a_lens() {
        // SAFETY: plain calls, paired; the windows are made and destroyed by this thread.
        unsafe {
            assert!(MagInitialize().as_bool());
            let l = Glass::new(Lens {
                width: 300,
                height: 200,
                round: true,
            });
            let h = l.as_ref().map(|l| l.control.is_invalid());
            assert_eq!(h.ok(), Some(false));
            drop(l);
            let ear = ear().unwrap();
            let _ = DestroyWindow(ear);
            let _ = MagUninitialize();
        }
    }

    #[test]
    fn commands() {
        for c in [Command::In, Command::Ask, Command::Reload] {
            assert_eq!(Command::from_wparam(c as usize), Some(c));
        }
        assert_eq!(Command::from_wparam(99), None);
    }
}
