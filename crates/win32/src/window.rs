//! Window classes, owned windows and the window procedure.
//!
//! Each window owns a heap-allocated state holding its handler. The pointer lives in
//! `GWLP_USERDATA` from `WM_NCCREATE` until `WM_NCDESTROY`. Two hazards are handled here so
//! that handlers can be written in safe Rust:
//!
//! - **Re-entrancy.** A handler that calls an API which sends a message back to the same
//!   window (for example `SetWindowPos` sending `WM_SIZE`) would alias `&mut self`. The handler
//!   sits in a `RefCell`; a nested message that finds it borrowed goes to `DefWindowProcW`.
//!   Handlers must therefore not depend on seeing messages they cause themselves; for
//!   example, re-read the client size at paint time instead of trusting `WM_SIZE` alone,
//!   and close windows with [`Win::close`], never a synchronous `DestroyWindow`.
//!   Messages that were *posted* are another matter: some of Windows' calls run messages until
//!   they are done (`ShellExecuteEx` does where it can't find the program), and what was
//!   posted once ("draw a frame", "there is news") would be lost for good. Those come again
//!   when the handler is done ([`Missed`]).
//! - **Destruction during a call.** `WM_NCDESTROY` can arrive while an outer frame is still
//!   inside the handler. The state is only freed when the last frame using it returns.

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, Ordering};
use std::rc::Rc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW,
    DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, HWND_NOTOPMOST,
    HWND_TOPMOST, IDC_ARROW, ISMEX_NOSEND, InSendMessageEx, KillTimer, LoadCursorW, LoadIconW,
    PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE,
    SWP_NOZORDER, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WNDCLASSEXW, WS_CHILD,
    WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_MINIMIZEBOX, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_SYSMENU,
};
use windows::core::PCWSTR;

use crate::{Hwnd, Msg, PxRect, dpi, wide};

/// For a window that draws its own title bar: answers `WM_NCCALCSIZE` (with `wparam` 1) so
/// the client area takes the caption, while the side and bottom resize borders stay Windows'.
/// When maximized, the top is moved down by the frame Windows pushes off-screen, so nothing is
/// cut off. Returns the message result.
/// <https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-nccalcsize>
/// <https://learn.microsoft.com/en-us/windows/win32/dwm/customframe>
pub fn client_takes_caption(win: Win, m: &Msg) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::NCCALCSIZE_PARAMS;
    if m.wparam == 0 || m.lparam == 0 {
        return 0;
    }
    let p = m.lparam as *mut NCCALCSIZE_PARAMS;
    // SAFETY: for WM_NCCALCSIZE with wparam TRUE, lparam points at an NCCALCSIZE_PARAMS that is
    // valid for the duration of the message; we only read and write its first rectangle, and
    // DefWindowProcW is the documented default handler for the same pointer.
    unsafe {
        let top = (*p).rgrc[0].top;
        let r = DefWindowProcW(
            win.0.raw(),
            crate::msg::WM_NCCALCSIZE,
            WPARAM(m.wparam),
            LPARAM(m.lparam),
        );
        (*p).rgrc[0].top = top;
        if win.0.is_maximized() {
            (*p).rgrc[0].top += frame_thickness(win.dpi());
        }
        r.0
    }
}

/// The resize border's thickness in pixels at `dpi` (sizing frame plus padding).
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getsystemmetricsfordpi>
pub fn frame_thickness(dpi: u32) -> i32 {
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{SM_CXPADDEDBORDER, SM_CYSIZEFRAME};
    // SAFETY: plain queries.
    unsafe {
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// Receives the messages of one window. Return `Some(result)` to handle a message, or
/// `None` to let `DefWindowProcW` handle it.
pub trait WindowHandler {
    fn on_message(&mut self, win: Win, msg: Msg) -> Option<isize>;
}

/// A registered window class. Keep it alive for as long as windows of the class exist.
pub struct WindowClass {
    name: Vec<u16>,
    hinstance: HINSTANCE,
}

impl WindowClass {
    pub fn register(name: &str) -> crate::Result<Self> {
        Self::register_with(name, false)
    }

    /// Like [`WindowClass::register`]; `double_clicks` makes the class receive
    /// `WM_LBUTTONDBLCLK` (`CS_DBLCLKS`).
    pub fn register_with(name: &str, double_clicks: bool) -> crate::Result<Self> {
        let name = wide(name);
        // SAFETY: a null module name returns the handle of the current executable.
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(PCWSTR::null())? }.into();
        // SAFETY: IDC_ARROW is a predefined system cursor; no instance handle is needed.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW)? };
        // The program's own icon, resource 1 (build/resources.rs); none is not an error.
        // SAFETY: an integer resource id in the form the API documents; the icon is shared.
        let icon = unsafe { LoadIconW(Some(hinstance), PCWSTR(core::ptr::without_provenance(1))) };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: if double_clicks {
                CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS
            } else {
                CS_HREDRAW | CS_VREDRAW
            },
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            hCursor: cursor,
            hIcon: icon.unwrap_or_default(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `wc` and the class name buffer are valid for the call; the name is copied.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            let e = crate::Error::from_thread();
            // Registered before in this process, with this same window procedure.
            if e.code() != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(e);
            }
        }
        Ok(Self { name, hinstance })
    }
}

/// Set by [`keep_hidden`].
static KEEP_HIDDEN: AtomicBool = AtomicBool::new(false);

/// From now on none of this process's windows is ever shown or activated; everything else
/// works as usual. For measuring a shell process beside the one the user has running
/// (`crowshell --measure`).
pub fn keep_hidden() {
    KEEP_HIDDEN.store(true, Ordering::Relaxed);
}

fn kept_hidden() -> bool {
    KEEP_HIDDEN.load(Ordering::Relaxed)
}

/// What kind of top-level window to create.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WindowKind {
    /// An ordinary application window with a frame, shown in Alt+Tab and taskbars.
    #[default]
    Normal,
    /// An application window that stays above the others and never takes the focus, so that
    /// what is clicked in it can type into the window in front (the on-screen keyboard).
    /// Listed in taskbars.
    Aside,
    /// A shell surface: borderless popup, topmost, never activated by clicks
    /// (`WS_EX_NOACTIVATE`, so the user's foreground window keeps focus), and kept out of
    /// Alt+Tab and taskbars (`WS_EX_TOOLWINDOW`). Created at (0, 0); position it yourself.
    Dock,
    /// [`WindowKind::Dock`] drawn with per-pixel alpha (`WS_EX_LAYERED`, presented with
    /// `UpdateLayeredWindow` by `crow_render::LayeredSurface`). Fully transparent pixels let
    /// clicks through.
    LayeredDock,
    /// A layered popup that can take focus and keyboard input (launcher, menus): borderless,
    /// topmost, out of Alt+Tab, per-pixel alpha. Created hidden; show it with
    /// [`Win::show_and_activate`].
    LayeredPopup,
    /// An opaque, topmost popup that takes focus and keyboard input, out of Alt+Tab
    /// (screenshot overlay): drawn with an ordinary `Surface`. Created hidden.
    Popup,
    /// A layered, click-through overlay (tooltips): like `LayeredDock`, plus
    /// `WS_EX_TRANSPARENT`, so it never takes mouse input. Created hidden.
    Overlay,
    /// The desktop: a borderless popup out of Alt+Tab and taskbars that takes focus and
    /// keyboard input but always stays below every other window (`wndproc` puts it at the
    /// bottom of the z-order on every move, `WM_WINDOWPOSCHANGING`). Drawn with an ordinary
    /// `Surface`. Created hidden.
    Desktop,
    /// The desktop's icons over a [`crate::desktop_host`]: like `Desktop`, but layered (the
    /// wallpaper shows through) and kept right above the host ([`Win::keep_above`]).
    DesktopIcons,
    /// A gadget on the desktop: a layered popup out of Alt+Tab and taskbars that stays right
    /// above the desktop's icons and below every other window ([`Win::set_layer`]).
    /// Never takes focus unless `focus`. Created hidden.
    Gadget { focus: bool },
    /// A picture that lies right over another window of this thread, which owns it, and goes
    /// where it goes ([`Win::set_picture`]). Clicks pass through it. It has no pixels of its
    /// own: what it shows is composed (`crow_render::Composed`). Created hidden.
    Picture { over: Hwnd },
    /// The one entry in taskbars and Alt+Tab of several windows ([`WindowKind::Grouped`]),
    /// which are minimized, restored and brought to the front with it. Layered; where it
    /// goes, and that it is not seen there, is up to its program. Created hidden.
    Group,
    /// One of the windows of a [`WindowKind::Group`]: a layered popup that takes focus, among
    /// the other windows ([`Win::set_layer`]). Created hidden.
    /// <https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#owned-windows>
    Grouped { by: Hwnd },
    /// A part of another window, which may be another program's (a screen saver's preview):
    /// it moves, shows and goes with it. Created hidden, at its top left.
    Child { parent: Hwnd },
    /// A layered, click-through pane that is always right above one of our windows and goes
    /// with it when it is minimized or closed (a film's subtitles). Created hidden.
    /// <https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#owned-windows>
    Above { owner: Hwnd },
}

/// Where a gadget's window is among the others.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    /// Right above the desktop's icons, always.
    Desktop,
    /// In front of normal windows, until one comes in front of it.
    Front,
    /// Above all windows, always.
    Topmost,
}

/// How to create a window. Sizes are client-area sizes in device-independent pixels.
#[derive(Clone, Debug)]
pub struct WindowOptions {
    pub title: String,
    pub kind: WindowKind,
    pub width_dips: f32,
    pub height_dips: f32,
    /// Set for windows drawn entirely through DirectComposition. Leave off for
    /// `ID2D1HwndRenderTarget`, which presents through the redirection surface.
    pub no_redirection_bitmap: bool,
}

/// What came while the handler was busy, and is to come again.
#[derive(Default)]
struct Missed {
    posted: RefCell<Vec<(u32, usize, isize)>>,
    /// Windows takes a window that did nothing about `WM_PAINT` for painted.
    paint: Cell<bool>,
}

impl Missed {
    /// Of the programs' own messages, no more than this.
    const MOST: usize = 256;

    fn note(&self, msg: u32, wparam: WPARAM, lparam: LPARAM) {
        if msg == WM_PAINT {
            self.paint.set(true);
        }
        // A program's own, or registered ones; those that were sent had their answer.
        // <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-insendmessageex>
        // SAFETY: a plain query.
        if !(WM_APP..=0xFFFF).contains(&msg) || unsafe { InSendMessageEx(None) } != ISMEX_NOSEND {
            return;
        }
        let m = (msg, wparam.0, lparam.0);
        let mut all = self.posted.borrow_mut();
        if all.len() < Self::MOST && !all.contains(&m) {
            all.push(m);
        }
    }

    fn come_again(&self, win: Win) {
        for (msg, w, l) in self.posted.take() {
            win.post(msg, w, l);
        }
        if self.paint.take() {
            win.invalidate();
        }
    }
}

struct State {
    handler: RefCell<Box<dyn WindowHandler>>,
    missed: Missed,
    /// Number of `wndproc` frames currently using this state.
    depth: Cell<u32>,
    /// Set by `WM_NCDESTROY`; the state is freed when `depth` returns to zero.
    dead: Cell<bool>,
    alive: Rc<Cell<bool>>,
    /// The window draws its own title bar: `wndproc` answers `WM_NCCALCSIZE` itself, also
    /// when the message arrives while the handler is running (a frame change it caused).
    custom_caption: Cell<bool>,
    /// A desktop window: every z-order change sends it to the bottom.
    keep_bottom: Cell<bool>,
    /// Every z-order change puts it right above this window.
    keep_above: Cell<Option<Hwnd>>,
    /// A gadget: every z-order change puts it right above the desktop.
    on_desktop: Cell<bool>,
    /// The glass below it ([`crate::glass::Pane`]), which goes where it goes.
    glass: Cell<Option<Hwnd>>,
    /// The picture over it, which goes where it goes.
    picture: Cell<Option<Hwnd>>,
    /// Its frame is drawn as if the window were active, so an acrylic backdrop stays.
    look_active: Cell<bool>,
    /// Closing it (Alt+F4, `WM_CLOSE`) hides it and never destroys it.
    hide_on_close: Cell<bool>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.alive.set(false);
    }
}

/// An owned top-level window. Dropping it destroys the window if it still exists.
/// Not `Send`: a window belongs to the thread that created it.
pub struct Window {
    hwnd: Hwnd,
    kind: WindowKind,
    alive: Rc<Cell<bool>>,
}

impl Window {
    pub fn create(
        class: &WindowClass,
        opts: &WindowOptions,
        handler: Box<dyn WindowHandler>,
    ) -> crate::Result<Self> {
        let alive = Rc::new(Cell::new(true));
        let state = Box::into_raw(Box::new(State {
            handler: RefCell::new(handler),
            missed: Missed::default(),
            depth: Cell::new(0),
            dead: Cell::new(false),
            alive: alive.clone(),
            custom_caption: Cell::new(false),
            keep_bottom: Cell::new(opts.kind == WindowKind::Desktop),
            keep_above: Cell::new(None),
            on_desktop: Cell::new(matches!(opts.kind, WindowKind::Gadget { .. })),
            glass: Cell::new(None),
            picture: Cell::new(None),
            look_active: Cell::new(false),
            hide_on_close: Cell::new(false),
        }));

        let (style, mut ex_style) = match opts.kind {
            WindowKind::Normal => (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0)),
            WindowKind::Aside => (
                WS_OVERLAPPEDWINDOW,
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
            ),
            WindowKind::Dock => (
                WS_POPUP,
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            ),
            WindowKind::LayeredDock => (
                WS_POPUP,
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            ),
            WindowKind::LayeredPopup => {
                (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED)
            }
            WindowKind::Popup => (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_TOPMOST),
            WindowKind::Desktop => (WS_POPUP, WS_EX_TOOLWINDOW),
            WindowKind::DesktopIcons => (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_LAYERED),
            WindowKind::Picture { .. } => (
                WS_POPUP,
                WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOREDIRECTIONBITMAP,
            ),
            WindowKind::Child { .. } => (WS_CHILD, WINDOW_EX_STYLE(0)),
            WindowKind::Above { .. } => (
                WS_POPUP,
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            ),
            WindowKind::Group => (
                WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
                WS_EX_APPWINDOW | WS_EX_LAYERED,
            ),
            WindowKind::Grouped { .. } => (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_LAYERED),
            WindowKind::Gadget { focus: true } => (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_LAYERED),
            WindowKind::Gadget { focus: false } => (
                WS_POPUP,
                WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            ),
            WindowKind::Overlay => (
                WS_POPUP,
                WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
            ),
        };
        if opts.no_redirection_bitmap {
            ex_style |= WS_EX_NOREDIRECTIONBITMAP;
        }
        let (x, y) = match opts.kind {
            WindowKind::Normal => (CW_USEDEFAULT, CW_USEDEFAULT),
            _ => (0, 0),
        };
        let dpi_guess = dpi::system_dpi();
        let (w, h) = outer_size(
            opts.width_dips,
            opts.height_dips,
            style,
            ex_style,
            dpi_guess,
        );
        let title = wide(&opts.title);

        // SAFETY: class name and title buffers outlive the call. `state` is a valid pointer
        // passed through CREATESTRUCTW and adopted by wndproc at WM_NCCREATE.
        let created = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(class.name.as_ptr()),
                PCWSTR(title.as_ptr()),
                style,
                x,
                y,
                w,
                h,
                match opts.kind {
                    WindowKind::Above { owner } => Some(owner.raw()),
                    WindowKind::Child { parent } | WindowKind::Grouped { by: parent } => {
                        Some(parent.raw())
                    }
                    // Its owner: it stays above that.
                    WindowKind::Picture { over } => Some(over.raw()),
                    _ => None,
                },
                None,
                Some(class.hinstance),
                Some(state as *const core::ffi::c_void),
            )
        };
        let hwnd = match created {
            Ok(h) => Hwnd::from_raw(h),
            Err(e) => {
                // If WM_NCCREATE ran, WM_NCDESTROY also ran and freed the state. Otherwise
                // we still own it.
                if alive.get() {
                    // SAFETY: wndproc never adopted the pointer, so this is the only owner.
                    drop(unsafe { Box::from_raw(state) });
                }
                return Err(e);
            }
        };

        if matches!(opts.kind, WindowKind::Picture { .. }) {
            use windows::Win32::Foundation::COLORREF;
            use windows::Win32::UI::WindowsAndMessaging::{LWA_ALPHA, SetLayeredWindowAttributes};
            // SAFETY: our own layered window. Without this it would never show.
            let _ = unsafe { SetLayeredWindowAttributes(hwnd.raw(), COLORREF(0), 255, LWA_ALPHA) };
        }

        // The window was created at the system DPI. If it landed on a monitor with a
        // different DPI, resize it so the client area matches the requested DIP size.
        let win = Win(hwnd);
        let actual = win.dpi();
        if actual != dpi_guess {
            let (w, h) = outer_size(opts.width_dips, opts.height_dips, style, ex_style, actual);
            // SAFETY: valid owned window; only size changes.
            let _ = unsafe {
                SetWindowPos(
                    hwnd.raw(),
                    None,
                    0,
                    0,
                    w,
                    h,
                    SWP_NOZORDER
                        | SWP_NOACTIVATE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE,
                )
            };
        }
        // Windows puts it anywhere, as large as it wishes to be.
        if opts.kind == WindowKind::Normal {
            win.keep_on_display();
        }
        Ok(Self {
            hwnd,
            kind: opts.kind,
            alive,
        })
    }

    pub fn win(&self) -> Win {
        Win(self.hwnd)
    }

    /// Centers the window in `area` (virtual-screen pixels) and shows it without taking focus.
    /// Used to run test windows on another display without disturbing what the user is doing;
    /// in an empty area it stays hidden.
    pub fn show_inactive_in(&self, area: PxRect) {
        if area.width() <= 0 || kept_hidden() {
            if crate::trace::on() {
                self.win().post(crate::msg::WM_PAINT, 0, 0); // Windows doesn't ask
            }
            return;
        }
        let mut r = RECT::default();
        // SAFETY: valid owned window; `r` outlives the call.
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd.raw(), &mut r)
        };
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let left = area.left + (area.width() - w).max(0) / 2;
        let top = area.top + (area.height() - h).max(0) / 2;
        // SAFETY: valid owned window; position only, no activation or z-order change.
        let _ = unsafe {
            SetWindowPos(
                self.hwnd.raw(),
                None,
                left,
                top,
                0,
                0,
                SWP_NOZORDER | SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
            )
        };
        // SAFETY: as above; SW_SHOWNOACTIVATE does not change the foreground window.
        let _ = unsafe { ShowWindow(self.hwnd.raw(), SW_SHOWNOACTIVATE) };
    }

    /// Shows the window minimized, and leaves the one in front where it is.
    pub fn show_minimized(&self) {
        if kept_hidden() {
            return;
        }
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWMINNOACTIVE;
        // SAFETY: valid owned window; the return value is the previous visibility state.
        let _ = unsafe { ShowWindow(self.hwnd.raw(), SW_SHOWMINNOACTIVE) };
    }

    /// Shows the window maximized.
    pub fn show_maximized(&self) {
        if kept_hidden() {
            return;
        }
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWMAXIMIZED;
        // SAFETY: valid owned window; the return value is the previous visibility state.
        let _ = unsafe { ShowWindow(self.hwnd.raw(), SW_SHOWMAXIMIZED) };
    }

    /// Shows the window. Dock windows are shown without taking activation.
    pub fn show(&self) {
        if kept_hidden() {
            return;
        }
        let cmd = match self.kind {
            WindowKind::Normal => SW_SHOWNORMAL,
            _ => SW_SHOWNOACTIVATE,
        };
        // SAFETY: valid owned window; the return value is the previous visibility state.
        let _ = unsafe { ShowWindow(self.hwnd.raw(), cmd) };
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if self.alive.get() {
            // SAFETY: `alive` guarantees WM_NCDESTROY has not run, so the handle still
            // refers to this window and has not been recycled.
            let _ = unsafe { DestroyWindow(self.hwnd.raw()) };
        }
    }
}

fn outer_size(w: f32, h: f32, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, dpi: u32) -> (i32, i32) {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: dpi::to_px(w, dpi),
        bottom: dpi::to_px(h, dpi),
    };
    // SAFETY: `r` outlives the call. On failure the client size is used unchanged.
    let _ = unsafe { AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi) };
    (r.right - r.left, r.bottom - r.top)
}

/// Where a window was before it went fullscreen.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    at: windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT,
    style: isize,
}

thread_local! {
    /// The windows that are not drawn at their display's dpi ([`Win::draw_at`]).
    static DRAWN_AT: RefCell<Vec<(Hwnd, u32)>> = const { RefCell::new(Vec::new()) };
}

/// Where a window goes that is larger than there is room for, or sticks out of it: all of it
/// is to be seen.
fn fitted(r: PxRect, work: PxRect) -> Option<PxRect> {
    let (w, h) = (r.width().min(work.width()), r.height().min(work.height()));
    if w <= 0 || h <= 0 {
        return None;
    }
    let left = r.left.min(work.right - w).max(work.left);
    let top = r.top.min(work.bottom - h).max(work.top);
    let to = PxRect {
        left,
        top,
        right: left + w,
        bottom: top + h,
    };
    (to != r).then_some(to)
}

/// A handle to one of our own windows, passed to handlers. Copyable; operations on a
/// destroyed window fail harmlessly.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Win(Hwnd);

impl Win {
    pub fn hwnd(self) -> Hwnd {
        self.0
    }

    /// The dots per inch it is drawn at: its display's, or what [`Win::draw_at`] said.
    pub fn dpi(self) -> u32 {
        let said = DRAWN_AT.try_with(|all| {
            let all = all.borrow();
            all.iter().find(|x| x.0 == self.0).map(|x| x.1)
        });
        if let Ok(Some(d)) = said {
            return d;
        }
        // SAFETY: returns 0 for an invalid handle, which we map to the base DPI.
        let d = unsafe { GetDpiForWindow(self.0.raw()) };
        if d == 0 { dpi::BASE_DPI } else { d }
    }

    /// Has a window of this thread drawn at another dpi than its display's: smaller, to fit on it, or already that of the display it is about
    /// to be on.
    pub fn draw_at(self, dpi: u32) {
        DRAWN_AT.with_borrow_mut(|all| match all.iter_mut().find(|x| x.0 == self.0) {
            Some(x) => x.1 = dpi,
            None => all.push((self.0, dpi)),
        });
    }

    /// Makes it as large as its display has room for, and moves it into that.
    fn keep_on_display(self) {
        if let Some(r) = self.0.rect()
            && let Some(m) = crate::monitor::of_window(self.0)
            && let Some(r) = fitted(r, m.work)
        {
            self.set_rect_px(r.left, r.top, r.right, r.bottom);
        }
    }

    /// Client area size in physical pixels.
    pub fn client_size_px(self) -> (u32, u32) {
        let mut r = RECT::default();
        // SAFETY: `r` outlives the call.
        if unsafe { GetClientRect(self.0.raw(), &mut r) }.is_err() {
            return (0, 0);
        }
        (
            (r.right - r.left).max(0) as u32,
            (r.bottom - r.top).max(0) as u32,
        )
    }

    /// Schedules a repaint. Nothing is drawn until the message loop delivers `WM_PAINT`,
    /// so many invalidations in one batch produce one frame.
    pub fn invalidate(self) {
        // SAFETY: null rect means the whole client area.
        let _ = unsafe { InvalidateRect(Some(self.0.raw()), None, false) };
    }

    /// Has what needs painting painted now. Not from a window's own handler (which is not
    /// re-entrant): for a window that was just made.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-updatewindow>
    pub fn paint_now(self) {
        // SAFETY: our own window.
        let _ = unsafe { windows::Win32::Graphics::Gdi::UpdateWindow(self.0.raw()) };
    }

    /// Schedules a repaint of one part of the client area (physical pixels).
    pub fn invalidate_rect(self, r: PxRect) {
        let r = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        // SAFETY: `r` outlives the call.
        let _ = unsafe { InvalidateRect(Some(self.0.raw()), Some(&r), false) };
    }

    /// Validates the update region around `f`. Every `WM_PAINT` handler must call this,
    /// or Windows keeps sending `WM_PAINT` and the window renders continuously.
    pub fn paint<R>(self, f: impl FnOnce() -> R) -> R {
        self.paint_part(|_| f())
    }

    /// [`Win::paint`], telling `f` which part of the client area (physical pixels) needs
    /// painting.
    pub fn paint_part<R>(self, f: impl FnOnce(PxRect) -> R) -> R {
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: `ps` outlives both calls; BeginPaint/EndPaint are paired on all paths
        // because `f` cannot unwind (panic = "abort").
        unsafe { BeginPaint(self.0.raw(), &mut ps) };
        let r = f(PxRect {
            left: ps.rcPaint.left,
            top: ps.rcPaint.top,
            right: ps.rcPaint.right,
            bottom: ps.rcPaint.bottom,
        });
        // SAFETY: as above.
        let _ = unsafe { EndPaint(self.0.raw(), &ps) };
        r
    }

    pub fn set_rect_px(self, left: i32, top: i32, right: i32, bottom: i32) {
        // SAFETY: valid owned window; geometry only.
        let _ = unsafe {
            SetWindowPos(
                self.0.raw(),
                None,
                left,
                top,
                right - left,
                bottom - top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    /// Moves and sizes the window (virtual-screen pixels) and sets whether it stays above
    /// normal windows, without activating it.
    pub fn place(self, r: PxRect, topmost: bool) {
        let after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        // SAFETY: valid owned window; geometry and z-order only.
        let _ = unsafe {
            SetWindowPos(
                self.0.raw(),
                Some(after),
                r.left,
                r.top,
                r.width(),
                r.height(),
                SWP_NOACTIVATE,
            )
        };
    }

    /// The dots per inch any window is at.
    pub fn dpi_of(h: Hwnd) -> u32 {
        Win(h).dpi()
    }

    /// Keeps the window above all that are not, or no more, where and as large as it is, without
    /// activating it ("Keep on top").
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos>
    pub fn keep_on_top(self, on: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, SWP_NOSIZE};
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: valid owned window; z-order only.
        let _ = unsafe {
            SetWindowPos(
                self.0.raw(),
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }

    /// Puts an always-on-top window over the other ones of its kind, without activating it.
    pub fn raise_topmost(self) {
        use windows::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, SWP_NOSIZE};
        // SAFETY: valid owned window; z-order only.
        let _ = unsafe {
            SetWindowPos(
                self.0.raw(),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }

    /// Takes a window that isn't seen to the display that `at` is on, so that [`Win::dpi`] is
    /// that display's before the window is laid out and drawn for it.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/shellscalingapi/nf-shellscalingapi-getdpiformonitor>
    pub fn go_to_display(self, at: (i32, i32)) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_HIDEWINDOW, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
        };
        let h = self.0.raw();
        let (mut d, mut same) = (0, 0);
        // SAFETY: plain queries; the two numbers outlive the call.
        let known = unsafe {
            let to = MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST);
            GetDpiForMonitor(to, MDT_EFFECTIVE_DPI, &mut d, &mut same).is_ok()
        };
        if !known || d == self.dpi() {
            return;
        }
        let quiet = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: our own window; where it is, and whether it is seen. Should it only learn of
        // another display's dots while it is shown, it is, for a moment and at the size of the
        // transparent pixel that a layered window is while it's put away.
        unsafe {
            let _ = SetWindowPos(h, None, at.0, at.1, 0, 0, quiet | SWP_HIDEWINDOW);
            if self.dpi() != d {
                let stay = quiet | SWP_NOMOVE;
                let _ = SetWindowPos(h, None, 0, 0, 0, 0, stay | SWP_SHOWWINDOW);
                let _ = SetWindowPos(h, None, 0, 0, 0, 0, stay | SWP_HIDEWINDOW);
            }
        }
    }

    /// Converts a client-area point (physical pixels) to virtual-screen pixels.
    pub fn client_to_screen(self, x: i32, y: i32) -> (i32, i32) {
        let mut p = windows::Win32::Foundation::POINT { x, y };
        // SAFETY: valid owned window; `p` outlives the call.
        let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(self.0.raw(), &mut p) };
        (p.x, p.y)
    }

    pub fn screen_to_client(self, x: i32, y: i32) -> (i32, i32) {
        let mut p = windows::Win32::Foundation::POINT { x, y };
        // SAFETY: valid owned window; `p` outlives the call.
        let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(self.0.raw(), &mut p) };
        (p.x, p.y)
    }

    /// Makes Windows ask the window for its frame again (`WM_NCCALCSIZE`), after it changes
    /// how much of the frame it draws itself.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos>
    pub fn frame_changed(self) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        };
        // SAFETY: valid owned window; position and size are kept.
        let _ = unsafe {
            SetWindowPos(
                self.0.raw(),
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }

    /// Keeps the frame looking active when the window is not: Windows turns an acrylic
    /// backdrop solid in windows that look inactive.
    pub fn set_look_active(self, on: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, WM_NCACTIVATE};
        // SAFETY: as in `set_custom_caption`; then the frame of our own window is redrawn by
        // default processing.
        unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            let Some(st) = st.as_ref() else { return };
            if st.look_active.replace(on) != on {
                let active = on || GetForegroundWindow() == self.0.raw();
                DefWindowProcW(
                    self.0.raw(),
                    WM_NCACTIVATE,
                    WPARAM(active.into()),
                    LPARAM(-1),
                );
            }
        }
    }

    /// From now on a `WM_CLOSE` or `WM_SYSCOMMAND` `SC_CLOSE` (Alt+F4 while it has the
    /// keyboard, or another program closing it) hides the window instead of destroying it:
    /// for windows that are made once and shown again and again, the dock's panels. Its
    /// handler hears it first, to hide as Esc does ([`Msg::is_close`]); whatever it answers,
    /// the window is hidden then, and the message goes no further. Dropping the [`Window`]
    /// still destroys it.
    pub fn hide_on_close(self) {
        // SAFETY: as in `set_custom_caption`: only a `Cell` of the window's live state.
        unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            if let Some(st) = st.as_ref() {
                st.hide_on_close.set(true);
            }
        }
    }

    /// The glass that follows this window.
    pub(crate) fn set_glass(self, pane: Option<Hwnd>) {
        // SAFETY: as in `set_custom_caption`: only a `Cell` of the window's live state.
        unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            if let Some(st) = st.as_ref() {
                st.glass.set(pane);
            }
        }
    }

    /// The [`WindowKind::Picture`] that lies over this window from now on.
    pub fn set_picture(self, picture: Option<Hwnd>) {
        // SAFETY: as in `set_custom_caption`: only a `Cell` of the window's live state.
        unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            if let Some(st) = st.as_ref() {
                st.picture.set(picture);
            }
        }
        self.place_picture();
    }

    /// Puts the window's picture where the window is. Windows tells of most moves, not of
    /// those together with new pixels (`UpdateLayeredWindow`).
    pub fn place_picture(self) {
        // SAFETY: as above.
        let picture = unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            st.as_ref().and_then(|st| st.picture.get())
        };
        if let Some(p) = picture {
            lay_over(p, self.0);
        }
    }

    /// The window draws its own title bar from now on: the client area takes the caption
    /// (see [`client_takes_caption`]) and the frame is recalculated. Safe to call from a
    /// handler (`WM_CREATE`): the frame message is answered without the handler.
    pub fn set_custom_caption(self) {
        // SAFETY: GWLP_USERDATA holds 0 or the live `State` of this window (installed at
        // WM_NCCREATE, detached at WM_NCDESTROY); only a `Cell` is written.
        unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            if let Some(st) = st.as_ref() {
                st.custom_caption.set(true);
            }
            // Without a system menu Windows draws no caption buttons of its own; under a
            // translucent client area they would show through, doubled with the window's.
            use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, WS_SYSMENU};
            let style = GetWindowLongPtrW(self.0.raw(), GWL_STYLE);
            SetWindowLongPtrW(self.0.raw(), GWL_STYLE, style & !(WS_SYSMENU.0 as isize));
        }
        self.frame_changed();
    }

    /// Makes the window cover its whole monitor, without a frame, and returns what
    /// [`Win::leave_fullscreen`] needs to put it back.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowplacement>
    pub fn enter_fullscreen(self) -> Option<Placement> {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_STYLE, GetWindowPlacement, SWP_FRAMECHANGED, SWP_NOOWNERZORDER, WINDOWPLACEMENT,
        };
        let area = crate::monitor::of_window(self.0)?.monitor;
        let mut wp = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: our own live window; `wp` is initialized with its length and outlives the
        // call; only the style, position and size change.
        let style;
        // SAFETY: as above.
        unsafe {
            GetWindowPlacement(self.0.raw(), &mut wp).ok()?;
            style = GetWindowLongPtrW(self.0.raw(), GWL_STYLE);
            SetWindowLongPtrW(
                self.0.raw(),
                GWL_STYLE,
                style & !(WS_OVERLAPPEDWINDOW.0 as isize),
            );
            let _ = SetWindowPos(
                self.0.raw(),
                None,
                area.left,
                area.top,
                area.width(),
                area.height(),
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        }
        Some(Placement { at: wp, style })
    }

    /// Puts the window back as it was before [`Win::enter_fullscreen`].
    pub fn leave_fullscreen(self, p: &Placement) {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, SetWindowPlacement};
        // SAFETY: our own live window; style and placement were read from it.
        unsafe {
            let visible = windows::Win32::UI::WindowsAndMessaging::WS_VISIBLE.0 as isize;
            SetWindowLongPtrW(self.0.raw(), GWL_STYLE, p.style | visible);
            let _ = SetWindowPlacement(self.0.raw(), &p.at);
        }
        self.frame_changed();
    }

    /// Keeps the window right above another one (of any process) in the z-order from now on.
    pub fn keep_above(self, below: Hwnd) {
        // SAFETY: GWLP_USERDATA holds 0 or the live `State` of this window; only a `Cell` is
        // written.
        unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            if let Some(st) = st.as_ref() {
                st.keep_above.set(Some(below));
            }
        }
    }

    /// Puts a gadget's window in front or back on the desktop, without activating it.
    pub fn set_layer(self, layer: Layer) {
        use windows::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, SWP_NOSIZE};
        // SAFETY: as in `keep_above`.
        unsafe {
            let st = GetWindowLongPtrW(self.0.raw(), GWLP_USERDATA) as *const State;
            if let Some(st) = st.as_ref() {
                st.on_desktop.set(layer == Layer::Desktop);
            }
        }
        let after = match layer {
            Layer::Desktop => HWND_NOTOPMOST,
            Layer::Front => windows::Win32::UI::WindowsAndMessaging::HWND_TOP,
            Layer::Topmost => HWND_TOPMOST,
        };
        // SAFETY: valid owned window; z-order only. On the desktop, `wndproc` says where.
        let _ = unsafe {
            SetWindowPos(
                self.0.raw(),
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }

    /// Requests `WM_NCMOUSELEAVE` when the cursor leaves the window's non-client parts
    /// (custom caption buttons).
    pub fn track_mouse_leave_nonclient(self) {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE | windows::Win32::UI::Input::KeyboardAndMouse::TME_NONCLIENT,
            hwndTrack: self.0.raw(),
            dwHoverTime: 0,
        };
        // SAFETY: `tme` is fully initialized and outlives the call.
        let _ = unsafe { TrackMouseEvent(&mut tme) };
    }

    /// Keeps it out of pictures and films of the screen (the pill of a recording).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity>
    pub fn leave_out_of_captures(self) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
        };
        // SAFETY: our own window; a plain value.
        if let Err(e) = unsafe { SetWindowDisplayAffinity(self.0.raw(), WDA_EXCLUDEFROMCAPTURE) } {
            eprintln!("window stays in captures: {e}");
        }
    }

    /// Sets the window's title (shown in its title bar and in Alt+Tab).
    pub fn set_title(self, title: &str) {
        let t = wide(title);
        // SAFETY: valid owned window; the NUL-terminated title outlives the call.
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(
                self.0.raw(),
                PCWSTR(t.as_ptr()),
            )
        };
    }

    /// Shows the window without activating it, or hides it.
    pub fn set_visible(self, visible: bool) {
        if visible && kept_hidden() {
            return;
        }
        let cmd = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
        // SAFETY: valid owned window; the return value is the previous visibility state.
        let _ = unsafe { ShowWindow(self.0.raw(), cmd) };
    }

    /// Shows the window and brings it to the foreground (allowed while our process has the
    /// user's last input, for example right after a click on the dock). Returns whether
    /// activation was granted.
    pub fn show_and_activate(self) -> bool {
        if kept_hidden() {
            return true;
        }
        // SAFETY: valid owned window; the return value is the previous visibility state.
        let _ = unsafe { ShowWindow(self.0.raw(), SW_SHOWNORMAL) };
        self.0.activate()
    }

    /// One-shot or repeating timer delivered as `WM_TIMER` with `wparam == id`. Timers wake
    /// the thread; use them only for bounded work and kill them when done.
    pub fn set_timer(self, id: usize, ms: u32) {
        // SAFETY: no callback; WM_TIMER is posted to this window.
        unsafe { SetTimer(Some(self.0.raw()), id, ms, None) };
    }

    /// [`Win::set_timer`], up to `late` milliseconds late, so that Windows can have it go off
    /// with others and wake the processor once for all of them.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setcoalescabletimer>
    pub fn set_loose_timer(self, id: usize, ms: u32, late: u32) {
        use windows::Win32::UI::WindowsAndMessaging::SetCoalescableTimer;
        // SAFETY: no callback; WM_TIMER is posted to this window.
        unsafe { SetCoalescableTimer(Some(self.0.raw()), id, ms, None, late) };
    }

    /// Lets the mouse through a layered window, to what is behind it, or not.
    /// <https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features#layered-windows>
    pub fn set_click_through(self, on: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, SetWindowLongPtrW, WS_EX_TRANSPARENT,
        };
        // SAFETY: a valid owned window; only one extended style bit is changed.
        unsafe {
            let now = GetWindowLongPtrW(self.0.raw(), GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT.0 as isize;
            let want = if on { now | bit } else { now & !bit };
            if want != now {
                SetWindowLongPtrW(self.0.raw(), GWL_EXSTYLE, want);
            }
        }
    }

    pub fn kill_timer(self, id: usize) {
        // SAFETY: killing an unknown timer id fails harmlessly.
        let _ = unsafe { KillTimer(Some(self.0.raw()), id) };
    }

    /// Requests a single `WM_MOUSELEAVE` when the cursor leaves the client area.
    pub fn track_mouse_leave(self) {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.0.raw(),
            dwHoverTime: 0,
        };
        // SAFETY: `tme` is fully initialized and outlives the call.
        let _ = unsafe { TrackMouseEvent(&mut tme) };
    }

    /// Sends mouse input to this window while a button is held, even outside it (dragging).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setcapture>
    pub fn set_capture(self) {
        // SAFETY: a plain call on our own window.
        let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.0.raw()) };
    }

    /// Ends [`Win::set_capture`].
    pub fn release_capture(self) {
        // SAFETY: no arguments; harmless without capture.
        let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture() };
    }

    /// Why Windows should not shut down now; it shows this to the user, who can do it all the
    /// same. `None`: it may again. The window has to answer `WM_QUERYENDSESSION` with 0 too.
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-shutdownblockreasoncreate>
    pub fn hold_shutdown(self, why: Option<&str>) {
        use windows::Win32::System::Shutdown::{
            ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy,
        };
        // SAFETY: our own window, on its thread; the text is NUL-terminated and outlives the
        // call. Failing is harmless: Windows then shuts down as ever.
        let _ = unsafe {
            match why {
                Some(t) => {
                    let t = crate::wide(t);
                    ShutdownBlockReasonCreate(self.0.raw(), PCWSTR(t.as_ptr()))
                }
                None => ShutdownBlockReasonDestroy(self.0.raw()),
            }
        };
    }

    /// Hides the window.
    pub fn hide(self) {
        // SAFETY: valid owned window; the return value is the previous visibility state.
        let _ = unsafe { ShowWindow(self.0.raw(), SW_HIDE) };
    }

    /// Its parts that are windows of their own ([`WindowKind::Child`]) are left out when it
    /// is drawn.
    pub fn clip_children(self) {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, WS_CLIPCHILDREN};
        // SAFETY: our own live window; one style bit is added.
        unsafe {
            let style = GetWindowLongPtrW(self.0.raw(), GWL_STYLE);
            SetWindowLongPtrW(self.0.raw(), GWL_STYLE, style | WS_CLIPCHILDREN.0 as isize);
        }
    }

    /// Files can be dropped on the window from now on; they arrive as `WM_DROPFILES`
    /// ([`Msg::dropped_files`]).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-dragacceptfiles>
    pub fn accept_files(self) {
        // SAFETY: a plain call on our own window.
        unsafe { windows::Win32::UI::Shell::DragAcceptFiles(self.0.raw(), true) };
    }

    pub fn post(self, msg: u32, wparam: usize, lparam: isize) {
        // SAFETY: posting copies the values; no pointers are transferred.
        let _ = unsafe { PostMessageW(Some(self.0.raw()), msg, WPARAM(wparam), LPARAM(lparam)) };
    }

    /// Asks the window to close by posting `WM_CLOSE`. Default handling destroys it on a
    /// later dispatch, when no handler frame is active, so the handler sees `WM_DESTROY`.
    ///
    /// There is deliberately no synchronous `destroy()`: `DestroyWindow` called from inside
    /// a handler sends `WM_DESTROY` re-entrantly, the handler is still borrowed, and the
    /// message silently falls through to `DefWindowProcW` (so, for example, the quit
    /// message is never posted).
    pub fn close(self) {
        self.post(crate::msg::WM_CLOSE, 0, 0);
    }
}

/// Puts a picture where its window is, or hides it with it.
fn lay_over(picture: Hwnd, window: Hwnd) {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible, SWP_SHOWWINDOW};
    let mut r = RECT::default();
    // SAFETY: two windows of this thread; `r` outlives the call. Nothing is activated.
    unsafe {
        if !IsWindowVisible(window.raw()).as_bool() || GetWindowRect(window.raw(), &mut r).is_err()
        {
            let _ = ShowWindow(picture.raw(), SW_HIDE);
            return;
        }
        let _ = SetWindowPos(
            picture.raw(),
            None,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// The window of the desktop's icons: CrowShell's, or Explorer's.
fn desktop() -> Option<Hwnd> {
    Hwnd::find_by_class("CrowShell.Desktop").or_else(|| Hwnd::find_by_class("Progman"))
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lparam points to the CREATESTRUCTW of this window, and
        // lpCreateParams is the `State` pointer passed by `Window::create`.
        unsafe {
            let cs = lparam.0 as *const CREATESTRUCTW;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
        }
    }

    // SAFETY: GWLP_USERDATA holds either 0 or a live `State` pointer installed above.
    let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const State;
    let mut wparam = wparam;
    if state.is_null() {
        // Messages before WM_NCCREATE (such as WM_GETMINMAXINFO) and after WM_NCDESTROY.
        // SAFETY: default processing with the original arguments.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: the state is freed only when `depth` is zero and `dead` is set, so it stays
    // valid for the whole of this frame.
    let st = unsafe { &*state };
    st.depth.set(st.depth.get() + 1);

    if msg == windows::Win32::UI::WindowsAndMessaging::WM_WINDOWPOSCHANGING && st.keep_bottom.get()
    {
        use windows::Win32::UI::WindowsAndMessaging::{HWND_BOTTOM, SWP_NOZORDER, WINDOWPOS};
        // SAFETY: for WM_WINDOWPOSCHANGING, lparam points to the WINDOWPOS of the change,
        // which the window may modify before it happens (documented).
        unsafe {
            if let Some(wp) = (lparam.0 as *mut WINDOWPOS).as_mut()
                && wp.flags.0 & SWP_NOZORDER.0 == 0
            {
                wp.hwndInsertAfter = HWND_BOTTOM;
            }
        }
    }

    if msg == windows::Win32::UI::WindowsAndMessaging::WM_WINDOWPOSCHANGING
        && let Some(below) = st
            .keep_above
            .get()
            .or_else(|| st.on_desktop.get().then(desktop).flatten())
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            GW_HWNDPREV, GetWindow, HWND_TOP, SWP_NOZORDER, WINDOWPOS,
        };
        // SAFETY: as above; `below` may be gone, then GetWindow fails.
        unsafe {
            if let Some(wp) = (lparam.0 as *mut WINDOWPOS).as_mut()
                && wp.flags.0 & SWP_NOZORDER.0 == 0
            {
                match GetWindow(below.raw(), GW_HWNDPREV) {
                    Ok(h) if h == hwnd => wp.flags |= SWP_NOZORDER,
                    Ok(h) => wp.hwndInsertAfter = h,
                    Err(_) => wp.hwndInsertAfter = HWND_TOP,
                }
            }
        }
    }

    if msg == crate::msg::WM_NCCALCSIZE && wparam.0 == 1 && st.custom_caption.get() {
        let r = client_takes_caption(
            Win(Hwnd::from_raw(hwnd)),
            &Msg {
                id: msg,
                wparam: wparam.0,
                lparam: lparam.0,
            },
        );
        st.depth.set(st.depth.get() - 1);
        return LRESULT(r);
    }

    if msg == windows::Win32::UI::WindowsAndMessaging::WM_NCACTIVATE && st.look_active.get() {
        wparam = WPARAM(1);
    }

    if msg == windows::Win32::UI::WindowsAndMessaging::WM_WINDOWPOSCHANGED {
        if let Some(pane) = st.glass.get() {
            crate::glass::follow(pane, Hwnd::from_raw(hwnd));
        }
        if let Some(picture) = st.picture.get() {
            lay_over(picture, Hwnd::from_raw(hwnd));
        }
    }

    let win = Win(Hwnd::from_raw(hwnd));
    let handled = match st.handler.try_borrow_mut() {
        Ok(mut h) => {
            let handled = h.on_message(
                win,
                Msg {
                    id: msg,
                    wparam: wparam.0,
                    lparam: lparam.0,
                },
            );
            drop(h);
            st.missed.come_again(win);
            handled
        }
        Err(_) => {
            // Re-entrant: a message while the handler is running.
            st.missed.note(msg, wparam, lparam);
            None
        }
    };

    if msg == WM_NCDESTROY {
        // SAFETY: detaching the pointer so no later message can reach the state.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        st.dead.set(true);
        let _ = DRAWN_AT.try_with(|all| all.borrow_mut().retain(|x| x.0 != win.hwnd()));
    }

    let closing = Msg {
        id: msg,
        wparam: wparam.0,
        lparam: lparam.0,
    };
    let result = match handled {
        // Whatever its handler did with it: it is never destroyed by it.
        _ if st.hide_on_close.get() && closing.is_close() => {
            // SAFETY: our own live window; the return value is the previous visibility state.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            LRESULT(0)
        }
        Some(r) => LRESULT(r),
        // SAFETY: default processing with the original arguments.
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    };

    st.depth.set(st.depth.get() - 1);
    if st.dead.get() && st.depth.get() == 0 {
        // SAFETY: the pointer came from Box::into_raw in `Window::create`, it has been
        // detached from the window, and no other frame is using it.
        drop(unsafe { Box::from_raw(state as *mut State) });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg;
    use std::rc::Rc;

    const GO: u32 = WM_APP + 1;
    const NEWS: u32 = WM_APP + 2;
    const DONE: u32 = WM_APP + 3;

    /// Handles messages while it handles one, as some of Windows' calls do.
    struct Busy(Rc<RefCell<Vec<usize>>>);

    impl WindowHandler for Busy {
        fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
            match m.id {
                GO => {
                    for n in [1, 2, 2, 3] {
                        win.post(NEWS, n, 0);
                    }
                    assert_eq!(msg::handle_waiting(), None);
                    assert!(self.0.borrow().is_empty(), "not while it is busy");
                    win.post(DONE, 0, 0);
                }
                NEWS => self.0.borrow_mut().push(m.wparam),
                DONE => msg::post_quit(0),
                _ => return None,
            }
            Some(0)
        }
    }

    /// Answers nothing.
    struct Quiet;

    impl WindowHandler for Quiet {
        fn on_message(&mut self, _: Win, _: Msg) -> Option<isize> {
            None
        }
    }

    #[test]
    fn alt_f4_hides_a_panel_and_leaves_it_there() {
        let class = WindowClass::register("CrowShell.CloseTest").unwrap();
        let options = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup, // never given pixels: nothing is seen
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &options, Box::new(Quiet)).unwrap();
        let win = window.win();
        win.hide_on_close();
        win.set_rect_px(-32000, -32000, -31999, -31999);
        for (id, wparam) in [
            (msg::WM_SYSCOMMAND, msg::SC_CLOSE),
            (msg::WM_SYSCOMMAND, msg::SC_CLOSE | 3), // the low bits are Windows' own
            (msg::WM_CLOSE, 0),
        ] {
            win.set_visible(true);
            assert!(win.hwnd().is_visible());
            win.post(id, wparam, 0);
            assert_eq!(msg::handle_waiting(), None);
            assert!(win.hwnd().is_window(), "{id:#x} destroyed it");
            assert!(!win.hwnd().is_visible(), "{id:#x} left it seen");
        }
        // Without it a close still destroys the window, as always.
        let other = Window::create(&class, &options, Box::new(Quiet)).unwrap();
        other.win().post(msg::WM_CLOSE, 0, 0);
        assert_eq!(msg::handle_waiting(), None);
        assert!(!other.win().hwnd().is_window());
    }

    #[test]
    fn a_window_is_all_on_its_display() {
        let r = |l, t, r, b| PxRect {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let work = r(1920, 0, 2400, 400);
        assert_eq!(fitted(r(2000, 100, 2100, 200), work), None);
        assert_eq!(fitted(work, work), None);
        // Larger than it, or only out of it.
        assert_eq!(fitted(r(1940, 20, 2560, 1560), work), Some(work));
        assert_eq!(
            fitted(r(2100, 300, 2500, 500), work),
            Some(r(2000, 200, 2400, 400))
        );
        assert_eq!(fitted(r(0, 0, 10, 10), PxRect::default()), None);
    }

    #[test]
    fn what_was_posted_to_a_busy_handler_comes_again() {
        let class = WindowClass::register("CrowShell.BusyTest").unwrap();
        let options = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup, // created hidden, and stays so
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let got = Rc::new(RefCell::new(Vec::new()));
        let window = Window::create(&class, &options, Box::new(Busy(got.clone()))).unwrap();
        window.win().post(GO, 0, 0);
        msg::run_message_loop();
        // Posted again after DONE was: they come before the loop ends or not at all.
        msg::handle_waiting();
        assert_eq!(*got.borrow(), [1, 2, 3]);
    }
}
