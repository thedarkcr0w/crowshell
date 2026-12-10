//! Live glass behind our shaped shell surfaces: what is behind the window, blurred by the
//! window manager on the GPU, in rounded shapes.
//!
//! A [`Pane`] is a second window kept right below a layered one. It has no pixels of its own:
//! a composition visual with the *host backdrop* brush covers each shape, so a frame costs
//! nothing here (DWM blurs, and only when something behind changes). Clicks pass through it.
//!
//! Microsoft Learn: `Compositor.CreateHostBackdropBrush`, `DWMWA_USE_HOSTBACKDROPBRUSH`,
//! `ICompositorDesktopInterop::CreateDesktopWindowTarget`, "Using the Visual layer with Win32".

use std::cell::Cell;

use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBackdropBrush, Compositor, ContainerVisual, RectangleClip, SpriteVisual,
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect,
    HWND_TOPMOST, IsWindowVisible, LWA_ALPHA, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, Interface, PCWSTR, w};
use windows_numerics::{Vector2, Vector3};

use crate::window::Win;
use crate::{Hwnd, PxRect, Result};

const CLASS: PCWSTR = w!("CrowShell.Glass");

/// The thread's compositor, made at the first pane.
struct Shared {
    compositor: Compositor,
    brush: CompositionBackdropBrush,
    /// The compositor needs the thread's dispatcher queue alive (our message loop runs it).
    _queue: Option<DispatcherQueueController>,
}

thread_local! {
    /// Never freed: the thread's COM apartment is gone by the time thread locals are, and
    /// releasing the compositor then reads memory that is not there any more.
    static SHARED: Cell<Option<&'static Shared>> = const { Cell::new(None) };
}

fn with_shared<T>(f: impl FnOnce(&Shared) -> Result<T>) -> Result<T> {
    if let Some(s) = SHARED.get() {
        return f(s);
    }
    let options = DispatcherQueueOptions {
        dwSize: size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    };
    // SAFETY: initialized options. Fails harmlessly when the thread has a queue.
    let queue = unsafe { CreateDispatcherQueueController(options) }.ok();
    let compositor = Compositor::new()?;
    let brush = compositor.CreateHostBackdropBrush()?;
    let s: &'static Shared = Box::leak(Box::new(Shared {
        compositor,
        brush,
        _queue: queue,
    }));
    SHARED.set(Some(s));
    f(s)
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: default processing with the original arguments.
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// A rounded piece of glass, in physical pixels from the window's top-left corner.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub rect: PxRect,
    pub radius: f32,
}

/// Blurred glass below one of our windows. Follows it; gone when dropped.
pub struct Pane {
    front: Win,
    hwnd: Hwnd,
    root: ContainerVisual,
    sprites: Vec<(SpriteVisual, RectangleClip)>,
    shapes: Vec<Shape>,
    alpha: u8,
    _target: DesktopWindowTarget,
}

impl Pane {
    pub fn behind(front: Win) -> Result<Self> {
        // SAFETY: plain class registration (again is an error that does not matter) and a
        // window of ours; the composition objects are released with the pane.
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: hinstance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?;
            // From here on the window is destroyed with the pane.
            let made = (|| {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
                let on = BOOL(1);
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_HOSTBACKDROPBRUSH,
                    &on as *const BOOL as *const _,
                    size_of::<BOOL>() as u32,
                )?;
                with_shared(|s| {
                    let interop: ICompositorDesktopInterop = s.compositor.cast()?;
                    let target = interop.CreateDesktopWindowTarget(hwnd, true)?;
                    let root = s.compositor.CreateContainerVisual()?;
                    root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
                    target.SetRoot(&root)?;
                    Ok((target, root))
                })
            })();
            let (target, root) = match made {
                Ok(m) => m,
                Err(e) => {
                    let _ = DestroyWindow(hwnd);
                    return Err(e);
                }
            };
            let hwnd = Hwnd::from_raw(hwnd);
            front.set_glass(Some(hwnd));
            Ok(Self {
                front,
                hwnd,
                root,
                sprites: Vec::new(),
                shapes: Vec::new(),
                alpha: 255,
                _target: target,
            })
        }
    }

    /// Where the glass is, and how opaque (as the window in front fades). Cheap when nothing
    /// changed.
    pub fn set(&mut self, shapes: &[Shape], alpha: u8) -> Result<()> {
        if alpha != self.alpha {
            self.root.SetOpacity(alpha as f32 / 255.0)?;
            self.alpha = alpha;
        }
        if shapes != self.shapes {
            let children = self.root.Children()?;
            while self.sprites.len() < shapes.len() {
                let made = with_shared(|s| {
                    let v = s.compositor.CreateSpriteVisual()?;
                    v.SetBrush(&s.brush)?;
                    let clip = s.compositor.CreateRectangleClip()?;
                    v.SetClip(&clip)?;
                    Ok((v, clip))
                })?;
                children.InsertAtTop(&made.0)?;
                self.sprites.push(made);
            }
            for (v, _) in self.sprites.drain(shapes.len()..) {
                children.Remove(&v)?;
            }
            for (s, (v, clip)) in shapes.iter().zip(&self.sprites) {
                let (w, h) = (s.rect.width() as f32, s.rect.height() as f32);
                v.SetOffset(Vector3 {
                    x: s.rect.left as f32,
                    y: s.rect.top as f32,
                    z: 0.0,
                })?;
                v.SetSize(Vector2 { x: w, y: h })?;
                clip.SetRight(w)?;
                clip.SetBottom(h)?;
                let r = Vector2 {
                    x: s.radius,
                    y: s.radius,
                };
                clip.SetTopLeftRadius(r)?;
                clip.SetTopRightRadius(r)?;
                clip.SetBottomLeftRadius(r)?;
                clip.SetBottomRightRadius(r)?;
            }
            self.shapes = shapes.to_vec();
        }
        follow(self.hwnd, self.front.hwnd());
        Ok(())
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.front.set_glass(None);
        // SAFETY: our own window, destroyed once; it has no state of ours.
        let _ = unsafe { DestroyWindow(self.hwnd.raw()) };
    }
}

/// Puts a pane right below its window, or hides it with it.
pub(crate) fn follow(pane: Hwnd, front: Hwnd) {
    let mut r = RECT::default();
    // SAFETY: two windows of this thread; `r` outlives the call. Neither call activates.
    unsafe {
        if !IsWindowVisible(front.raw()).as_bool() || GetWindowRect(front.raw(), &mut r).is_err() {
            let _ = ShowWindow(pane.raw(), SW_HIDE);
            return;
        }
        let topmost = |h: Hwnd| GetWindowLongPtrW(h.raw(), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0;
        if topmost(front) != 0 && topmost(pane) == 0 {
            let keep = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
            let _ = SetWindowPos(pane.raw(), Some(HWND_TOPMOST), 0, 0, 0, 0, keep);
        }
        let _ = SetWindowPos(
            pane.raw(),
            Some(front.raw()),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}
