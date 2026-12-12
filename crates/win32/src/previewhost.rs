//! Windows' preview handlers, hosted as Explorer's preview pane hosts them: the program that
//! registered itself for a kind of file (`.ttf`: Windows' font previewer; `.pdf`: Edge's or
//! Adobe's; `.docx`: Word's; mail, `.rtf`, films and songs) draws it into a window of ours.
//!
//! Only handlers that run in a process of their own are taken (`prevhost.exe`, or another
//! surrogate their AppID names: `CLSCTX_LOCAL_SERVER`); one that would only load into ours is
//! not, so that a handler that crashes or hangs takes nothing of ours with it. Everything said
//! to a handler is said on a thread of its own ([`Host`]), in a multithreaded apartment, so
//! that the window's thread never waits on it: it only moves, shows and hides its own window,
//! inside which the handler puts its own.
//!
//! The handler is found by `AssocQueryStringW(ASSOCSTR_SHELLEXTENSION)` with the preview
//! handler's interface id, as Explorer finds it (the extension's, its ProgID's or
//! `SystemFileAssociations`' `shellex\{8895b1c6-…}`); it is given the file as a stream where
//! it takes one ("strongly preferred"), else as a shell item, else as a path.
//!
//! Microsoft Learn:
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/preview-handlers>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/building-preview-handlers>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ipreviewhandler>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ipreviewhandlervisuals>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propsys/nn-propsys-iinitializewithstream>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-iinitializewithitem>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/propsys/nn-propsys-iinitializewithfile>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-assocquerystringw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-shcreatestreamonfileex>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-printwindow>

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, E_FAIL, HWND, RECT};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CLSIDFromString, CoCreateInstance};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithFile, IInitializeWithStream};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NOTRUNCATE, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW,
    IInitializeWithItem, IPreviewHandler, IPreviewHandlerVisuals, IShellItem,
    SHCreateItemFromParsingName, SHCreateStreamOnFileEx,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR};

use crate::shell::Bgra;
use crate::{Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

/// `IPreviewHandler`'s interface id, under which a kind of file names its handler.
const SHELLEX: &str = "{8895b1c6-b41f-4c1c-a562-0d564250836f}";
/// `STGM_READ`.
const READ: u32 = 0;
/// `STGM_SHARE_DENY_NONE`: the file stays open to everyone else meanwhile.
const SHARE_DENY_NONE: u32 = 0x40;
const CLASS: &str = "CrowShell.PreviewHost";

/// The class of a kind of file's preview handler.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Handler(GUID);

/// The preview handler registered for files like `path` (by its extension), if there is one.
/// Reads the registry only; the file itself is not touched.
pub fn handler_for(path: &Path) -> Option<Handler> {
    let ext = path.extension()?.to_string_lossy();
    if ext.is_empty() {
        return None;
    }
    let assoc = crate::wide(&format!(".{ext}"));
    let extra = crate::wide(SHELLEX);
    let mut buf = [0u16; 64];
    let mut len = buf.len() as u32;
    // SAFETY: NUL-terminated strings; the buffer and its length in characters go together and
    // outlive the call.
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN | ASSOCF_NOTRUNCATE,
            ASSOCSTR_SHELLEXTENSION,
            PCWSTR(assoc.as_ptr()),
            PCWSTR(extra.as_ptr()),
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if hr.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0)?;
    let text = String::from_utf16_lossy(&buf[..n]);
    clsid(&text).map(Handler)
}

/// A class id written as `{xxxxxxxx-xxxx-…}`.
fn clsid(text: &str) -> Option<GUID> {
    let t = text.trim();
    if !(t.starts_with('{') && t.ends_with('}') && t.len() == 38) {
        return None;
    }
    let w = crate::wide(t);
    // SAFETY: a NUL-terminated string that outlives the call.
    unsafe { CLSIDFromString(PCWSTR(w.as_ptr())) }.ok()
}

/// The colors a handler that takes them draws with: background and text, `0x00BBGGRR`.
#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub back: u32,
    pub text: u32,
}

/// A handler that shows a file.
struct Loaded(IPreviewHandler);

impl Drop for Loaded {
    fn drop(&mut self) {
        // SAFETY: a live proxy of this apartment; the handler lets go of the file and its
        // window. Its answer changes nothing: it goes either way.
        let _ = unsafe { self.0.Unload() };
    }
}

/// Has a handler show `path` in `into`, in the part of it `(0, 0, w, h)` (pixels). Blocking:
/// the handler's process may have to start, and it reads the file. `still` says whether it is
/// still wanted; between the steps it is asked.
fn load(
    path: &Path,
    handler: Handler,
    into: Hwnd,
    (w, h): (i32, i32),
    colors: Colors,
    still: &dyn Fn() -> bool,
) -> crate::Result<Loaded> {
    // A file that can't be reached (a share that is gone) is handed to nobody, nor one from
    // the internet.
    if std::fs::metadata(path).is_err() || !may_show(path) || !still() {
        return Err(E_FAIL.into());
    }
    // SAFETY: a class id read from the registry; out of process only.
    let p: IPreviewHandler = unsafe { CoCreateInstance(&handler.0, None, CLSCTX_LOCAL_SERVER)? };
    let loaded = Loaded(p);
    let p = &loaded.0;
    initialize(p, path)?;
    if !still() {
        return Err(E_FAIL.into());
    }
    if let Ok(v) = p.cast::<IPreviewHandlerVisuals>() {
        // SAFETY: plain values; a handler that ignores them draws in its own colors.
        unsafe {
            let _ = v.SetBackgroundColor(COLORREF(colors.back));
            let _ = v.SetTextColor(COLORREF(colors.text));
        }
    }
    let r = RECT {
        left: 0,
        top: 0,
        right: w.max(1),
        bottom: h.max(1),
    };
    // SAFETY: `into` is a live window of this process (the host keeps it until this thread is
    // done with it); `r` outlives the call, which copies it.
    unsafe {
        p.SetWindow(into.raw(), &r)?;
        p.DoPreview()?;
    }
    Ok(loaded)
}

/// Whether a handler may be given the file: not one marked as coming from the internet (or a
/// zone less trusted, `Zone.Identifier`), which Explorer's preview pane has not shown either
/// since Windows' security update of October 2025: a handler that reads what such a file
/// links to (a document's pictures on another server) hands that server the user's sign-in
/// (NTLM).
fn may_show(path: &Path) -> bool {
    !crate::fileinfo::from_internet(path)
}

/// Gives the handler the file: as a stream where it takes one, else as a shell item, else as a
/// path. Where one way fails (an item in a folder of the shell's own, such as Fonts, can't be
/// made) the next is tried.
fn initialize(p: &IPreviewHandler, path: &Path) -> crate::Result<()> {
    let wide = crate::wide(&path.to_string_lossy());
    let mut last: crate::Error = windows::Win32::Foundation::E_NOINTERFACE.into();
    if let Ok(i) = p.cast::<IInitializeWithStream>() {
        // SAFETY: a NUL-terminated path that outlives the call; the stream is read only and
        // shared with everyone, and the handler keeps its own reference.
        let r = unsafe {
            SHCreateStreamOnFileEx(
                PCWSTR(wide.as_ptr()),
                READ | SHARE_DENY_NONE,
                0,
                false,
                None,
            )
            .and_then(|s| i.Initialize(&s, READ))
        };
        match r {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    if let Ok(i) = p.cast::<IInitializeWithItem>() {
        // SAFETY: as above; the item is the handler's to keep.
        let r = unsafe {
            SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
                .and_then(|item| i.Initialize(&item, READ))
        };
        match r {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    if let Ok(i) = p.cast::<IInitializeWithFile>() {
        // SAFETY: as above.
        match unsafe { i.Initialize(PCWSTR(wide.as_ptr()), READ) } {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// What the host's thread is asked to do.
enum Job {
    Show {
        ticket: u64,
        path: PathBuf,
        handler: Handler,
        size: (i32, i32),
    },
    Size(i32, i32),
    Clear,
    Quit,
}

/// The window the handler's window lies in: it fills itself with the background color until
/// the handler draws over it.
struct Backdrop(u32);

impl WindowHandler for Backdrop {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        use windows::Win32::Graphics::Gdi::{
            CreateSolidBrush, DeleteObject, FillRect, GetDC, HGDIOBJ, ReleaseDC,
        };
        use windows::Win32::UI::WindowsAndMessaging::{WM_ERASEBKGND, WM_PAINT};
        match m.id {
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                let h = win.hwnd().raw();
                win.paint_part(|r| {
                    let r = RECT {
                        left: r.left,
                        top: r.top,
                        right: r.right,
                        bottom: r.bottom,
                    };
                    // SAFETY: a DC of our own window, released below; the brush is deleted
                    // after it was used.
                    unsafe {
                        let dc = GetDC(Some(h));
                        if !dc.is_invalid() {
                            let brush = CreateSolidBrush(COLORREF(self.0));
                            FillRect(dc, &r, brush);
                            let _ = DeleteObject(HGDIOBJ(brush.0));
                            ReleaseDC(Some(h), dc);
                        }
                    }
                });
                Some(0)
            }
            _ => None,
        }
    }
}

/// A window inside another, in which preview handlers show files: one at a time, loaded and
/// unloaded on a thread of its own. Its owner tells it what is selected and where it goes;
/// the thread posts `notify` to the owner when a file is shown (`wparam` the ticket [`ask`]
/// returned, `lparam` 1) or could not be (0); the owner hands that to [`Host::arrived`].
///
/// [`ask`]: Host::ask
pub struct Host {
    window: Window,
    _class: WindowClass,
    jobs: Sender<Job>,
    /// The last ticket asked for: what the thread is about is still wanted while it is this.
    latest: Arc<AtomicU64>,
    done: Receiver<()>,
    /// The thread let go of what it showed (after [`Job::Clear`]).
    cleared: Receiver<()>,
    ticket: u64,
    asked: Option<PathBuf>,
    shown: bool,
    /// Kept out of sight for a moment (something of the parent's lies over it).
    covered: bool,
    rect: Option<(i32, i32, i32, i32)>,
}

impl Host {
    /// A hidden window inside `parent` (which must leave its children out when it draws:
    /// `Win::clip_children`), and its thread.
    pub fn new(parent: Win, notify: u32, colors: Colors) -> crate::Result<Self> {
        let class = WindowClass::register(CLASS)?;
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::Child {
                parent: parent.hwnd(),
            },
            width_dips: 16.0,
            height_dips: 16.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &opts, Box::new(Backdrop(colors.back)))?;
        let into = window.win().hwnd();
        let (jobs, rx) = channel();
        let (done_tx, done) = channel();
        let (cleared_tx, cleared) = channel();
        let latest = Arc::new(AtomicU64::new(0));
        let still = latest.clone();
        std::thread::Builder::new()
            .name("preview handler".into())
            .spawn(move || {
                work(&rx, &cleared_tx, into, parent, notify, colors, &still);
                let _ = done_tx.send(());
            })
            .map_err(|_| crate::Error::from(E_FAIL))?;
        Ok(Self {
            window,
            _class: class,
            jobs,
            latest,
            done,
            cleared,
            ticket: 0,
            asked: None,
            shown: false,
            covered: false,
            rect: None,
        })
    }

    /// Shows `path` with `handler` from when it is ready (the window stays hidden until then).
    /// Nothing happens when that is what is shown or asked for already. Returns the ticket.
    pub fn ask(&mut self, path: &Path, handler: Handler) -> u64 {
        if self.asked.as_deref() == Some(path) {
            return self.ticket;
        }
        self.window.win().hide();
        self.shown = false;
        self.ticket += 1;
        self.latest.store(self.ticket, SeqCst);
        self.asked = Some(path.to_path_buf());
        let size = self.rect.map_or((1, 1), |(l, t, r, b)| (r - l, b - t));
        let _ = self.jobs.send(Job::Show {
            ticket: self.ticket,
            path: path.to_path_buf(),
            handler,
            size,
        });
        self.ticket
    }

    /// Nothing is shown any more: the window hides at once, the handler goes on its thread.
    pub fn clear(&mut self) {
        if self.asked.is_none() {
            return;
        }
        self.window.win().hide();
        self.shown = false;
        self.asked = None;
        self.ticket += 1;
        self.latest.store(self.ticket, SeqCst);
        let _ = self.jobs.send(Job::Clear);
    }

    /// As [`Host::clear`], and waits up to `within` for the handler to let go of the file: it
    /// is about to be renamed, moved or deleted, which a handler that holds it open prevents.
    /// What the handler's window asks this thread's windows as it goes is answered meanwhile:
    /// it would wait for that, and this for it.
    pub fn let_go(&mut self, within: Duration) {
        if self.asked.is_none() {
            return;
        }
        while self.cleared.try_recv().is_ok() {}
        self.clear();
        let end = Instant::now() + within;
        while self.cleared.try_recv().is_err() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            crate::msg::answer_sent(left.min(Duration::from_millis(5)));
        }
    }

    /// Where the window goes in its parent (client pixels: left, top, right, bottom).
    pub fn place(&mut self, l: i32, t: i32, r: i32, b: i32) {
        if self.rect == Some((l, t, r, b)) {
            return;
        }
        let resized = self
            .rect
            .is_none_or(|(ol, ot, or, ob)| (or - ol, ob - ot) != (r - l, b - t));
        self.rect = Some((l, t, r, b));
        self.window.win().set_rect_px(l, t, r, b);
        if resized && self.asked.is_some() {
            let _ = self.jobs.send(Job::Size(r - l, b - t));
        }
    }

    /// What the thread posted: whether the window shows something new now.
    pub fn arrived(&mut self, ticket: usize, shown: bool) -> bool {
        if ticket as u64 != self.ticket || self.asked.is_none() || !shown || self.shown {
            return false;
        }
        self.shown = true;
        if !self.covered {
            self.window.show();
        }
        true
    }

    /// Something the parent draws lies over the window for a while (a list that drops down):
    /// it is out of sight meanwhile, and the handler stays.
    pub fn cover(&mut self, covered: bool) {
        if covered == self.covered {
            return;
        }
        self.covered = covered;
        match (covered, self.shown) {
            (true, _) => self.window.win().hide(),
            (false, true) => self.window.show(),
            (false, false) => {}
        }
    }

    /// Whether `path` is shown by its handler now.
    pub fn shows(&self, path: &Path) -> bool {
        self.shown && self.asked.as_deref() == Some(path)
    }

    /// Whether a file is being shown or about to be.
    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }

    /// The parent was clicked: the keyboard comes back to it from the handler's window, which
    /// took it when it was clicked (to scroll, say).
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setfocus>
    pub fn give_back_focus(&self, parent: Win) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        use windows::Win32::UI::WindowsAndMessaging::IsChild;
        let host = self.window.win().hwnd().raw();
        // SAFETY: plain calls on window handles; one that went meanwhile is only not a child.
        unsafe {
            let f = GetFocus();
            if !f.is_invalid() && (f == host || IsChild(host, f).as_bool()) {
                let _ = SetFocus(Some(parent.hwnd().raw()));
            }
        }
    }
}

impl Drop for Host {
    /// The handler is let go of on its thread, which is waited for a moment only: one that
    /// hangs is left behind, in its own process.
    fn drop(&mut self) {
        self.window.win().hide();
        self.latest.store(u64::MAX, SeqCst);
        let _ = self.jobs.send(Job::Quit);
        // What its window asks ours as it goes is answered meanwhile ([`Host::let_go`]).
        let end = Instant::now() + Duration::from_millis(500);
        while self.done.try_recv().is_err() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            crate::msg::answer_sent(left.min(Duration::from_millis(5)));
        }
    }
}

/// The host's thread: does the last of what was asked, and lets go of what was before.
fn work(
    jobs: &Receiver<Job>,
    cleared: &Sender<()>,
    into: Hwnd,
    owner: Win,
    notify: u32,
    colors: Colors,
    latest: &AtomicU64,
) {
    let Ok(_mta) = crate::com::init_mta() else {
        // Nothing can be shown; every ask is answered so.
        while let Ok(j) = jobs.recv() {
            match j {
                Job::Show { ticket, .. } => owner.post(notify, ticket as usize, 0),
                Job::Quit => return,
                _ => {}
            }
        }
        return;
    };
    let mut now: Option<Loaded> = None;
    while let Ok(first) = jobs.recv() {
        let mut all = vec![first];
        all.extend(jobs.try_iter());
        // Only the last show, clear or quit counts, and the sizes after it.
        let from = all
            .iter()
            .rposition(|j| !matches!(j, Job::Size(..)))
            .unwrap_or(0);
        for j in all.drain(from..) {
            match j {
                Job::Quit => return,
                Job::Clear => {
                    now = None;
                    let _ = cleared.send(());
                }
                Job::Size(w, h) => {
                    if let Some(l) = &now {
                        let r = RECT {
                            left: 0,
                            top: 0,
                            right: w.max(1),
                            bottom: h.max(1),
                        };
                        // SAFETY: a live proxy; `r` outlives the call, which copies it.
                        let _ = unsafe { l.0.SetRect(&r) };
                    }
                }
                Job::Show {
                    ticket,
                    path,
                    handler,
                    size,
                } => {
                    now = None;
                    let still = || latest.load(SeqCst) == ticket;
                    match load(&path, handler, into, size, colors, &still) {
                        Ok(l) if still() => {
                            now = Some(l);
                            owner.post(notify, ticket as usize, 1);
                        }
                        Ok(_) => {}
                        Err(e) => {
                            if std::env::var_os("CROWSHELL_DEBUG").is_some() {
                                eprintln!("preview handler for {}: {e}", path.display());
                            }
                            owner.post(notify, ticket as usize, 0);
                        }
                    }
                }
            }
        }
    }
}

/// What a handler shows of `path` in `w` × `h` pixels, as a picture, for snapshots: drawn
/// into a window far off every display (shown, never activated: one that is not shown is
/// never drawn), and read with `PrintWindow`. Blocking: 1.5 s are given to the handler to
/// draw. A handler that only draws through the GPU may come out black. `None` when it could
/// not be loaded or showed nothing.
pub fn picture(path: &Path, handler: Handler, w: i32, h: i32, colors: Colors) -> Option<Bgra> {
    let path = path.to_path_buf();
    std::thread::Builder::new()
        .name("preview picture".into())
        .spawn(move || picture_here(&path, handler, w, h, colors))
        .ok()?
        .join()
        .ok()
        .flatten()
}

fn picture_here(path: &Path, handler: Handler, w: i32, h: i32, colors: Colors) -> Option<Bgra> {
    use windows::Win32::UI::WindowsAndMessaging::{GW_CHILD, GetWindow};
    // A single-threaded apartment: the handler's window, made in its process, is a child of
    // ours, and the messages that brings are answered while its calls are waited for.
    let _sta = crate::com::init_sta().ok()?;
    let class = WindowClass::register(CLASS).ok()?;
    let opts = WindowOptions {
        title: String::new(),
        kind: WindowKind::Popup,
        width_dips: 16.0,
        height_dips: 16.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(Backdrop(colors.back))).ok()?;
    let win = window.win();
    win.set_rect_px(-32000, -32000, -32000 + w, -32000 + h);
    {
        use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};
        // Shown, far off every display and never activated: a window that is not shown is
        // never drawn, by the handler neither, and prints black.
        // SAFETY: our own window; only its visibility changes.
        let _ = unsafe { ShowWindow(win.hwnd().raw(), SW_SHOWNOACTIVATE) };
    }
    let loaded = match load(path, handler, win.hwnd(), (w, h), colors, &|| true) {
        Ok(l) => l,
        Err(e) => {
            if std::env::var_os("CROWSHELL_DEBUG").is_some() {
                eprintln!("preview handler for {}: {e}", path.display());
            }
            return None;
        }
    };
    // Time to draw: what it posts to itself is done meanwhile, in its process.
    let until = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < until {
        let _ = crate::msg::handle_waiting();
        std::thread::sleep(Duration::from_millis(30));
    }
    // SAFETY: a window of ours that lives until the end of this function.
    let child = unsafe { GetWindow(win.hwnd().raw(), GW_CHILD) }.unwrap_or(HWND::default());
    // What the handler's window draws of itself (`WM_PRINT`) first, else what DWM composed
    // of it: nothing while the display is off, nor for a window far off every display, it
    // seems. A handler that draws only on WM_PAINT (the RTF previewer's RichEdit) comes out
    // as one color, and no picture is made of it.
    let data = [0, 2]
        .into_iter()
        .filter(|_| !child.is_invalid())
        .filter_map(|how| print(child, w, h, how))
        .find(|d| !one_color(d));
    drop(loaded);
    Some(Bgra {
        width: w as u32,
        height: h as u32,
        data: data?,
    })
}

/// A picture of one color is nothing that was drawn.
fn one_color(data: &[u8]) -> bool {
    let px = data.as_chunks::<4>().0;
    px.iter().all(|p| p == &px[0])
}

/// `PrintWindow` of `target` into `w` × `h` top-down BGRA pixels, opaque.
fn print(target: HWND, w: i32, h: i32, how: u32) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: every GDI object made here is released below on every path; `bits` points at
    // the section's w * h * 4 bytes while the bitmap lives and is copied before it goes.
    unsafe {
        let mem = CreateCompatibleDC(None);
        let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
        let data = match CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) if !bits.is_null() => {
                let old = SelectObject(mem, HGDIOBJ(bitmap.0));
                let ok = PrintWindow(target, mem, PRINT_WINDOW_FLAGS(how)).as_bool();
                let v = ok.then(|| {
                    let mut v =
                        core::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize)
                            .to_vec();
                    for px in v.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                    v
                });
                SelectObject(mem, old);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                v
            }
            _ => None,
        };
        let _ = DeleteDC(mem);
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_ids_are_read_as_written() {
        assert!(clsid("{8a7cae0e-5951-49cb-bf20-ab3fa1e44b01}").is_some());
        assert!(clsid(" {8A7CAE0E-5951-49CB-BF20-AB3FA1E44B01} ").is_some());
        assert_eq!(clsid("8a7cae0e-5951-49cb-bf20-ab3fa1e44b01"), None);
        assert_eq!(clsid("{nonsense}"), None);
        assert_eq!(clsid(""), None);
    }

    /// A file downloaded from the internet is handed to no handler; the same file without
    /// the mark is.
    #[test]
    fn nothing_from_the_internet_is_handed_over() {
        let dir = std::env::temp_dir().join(format!("crow-preview-mark-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("report.docx");
        std::fs::write(&f, b"PK").unwrap();
        assert!(may_show(&f));
        crate::fileinfo::mark(&f, 3).unwrap();
        let marked = may_show(&f);
        crate::fileinfo::mark(&f, 2).unwrap();
        let trusted = may_show(&f);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!marked && trusted);
    }

    #[test]
    fn nothing_without_an_extension() {
        assert_eq!(handler_for(Path::new(r"C:\x\README")), None);
        assert_eq!(handler_for(Path::new(r"C:\x\a.")), None);
        assert_eq!(
            handler_for(Path::new(r"C:\x\a.no-such-kind-of-file-at-all")),
            None
        );
    }

    /// Windows' font previewer, where it is registered (on every Windows 10 and 11).
    #[test]
    #[ignore = "starts prevhost.exe"]
    fn a_font_is_shown_by_windows_previewer() {
        // Not in Fonts, which is a folder of the shell's own: where users find fonts.
        let dir = std::env::temp_dir().join(format!("crow-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let font = dir.join("arial.ttf");
        std::fs::copy(r"C:\Windows\Fonts\arial.ttf", &font).unwrap();
        let font = font.as_path();
        let h = handler_for(font).expect("a handler for .ttf");
        let colors = Colors {
            back: 0x00242420,
            text: 0x00F7F5F5,
        };
        let p = picture(font, h, 400, 300, colors);
        let _ = std::fs::remove_dir_all(&dir);
        let p = p.expect("a picture");
        assert_eq!((p.width, p.height), (400, 300));
    }

    /// Tells what the host's thread posts.
    struct Owner(std::rc::Rc<std::cell::Cell<Option<(usize, isize)>>>);

    impl WindowHandler for Owner {
        fn on_message(&mut self, _win: Win, m: Msg) -> Option<isize> {
            if m.id == crate::msg::WM_APP + 77 {
                self.0.set(Some((m.wparam, m.lparam)));
                return Some(0);
            }
            None
        }
    }

    /// The handler lets go of the file shown at once when it is to be renamed: its window,
    /// in ours, asks ours something while it goes, which is answered meanwhile (it waited for
    /// all of the time given before). In a window that is never shown.
    #[test]
    #[ignore = "starts prevhost.exe"]
    fn the_handler_lets_go_at_once() {
        let _sta = crate::com::init_sta();
        let dir = std::env::temp_dir().join(format!("crow-let-go-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let font = dir.join("arial.ttf");
        std::fs::copy(r"C:\Windows\Fonts\arial.ttf", &font).unwrap();
        let h = handler_for(&font).expect("a handler for .ttf");
        let class = WindowClass::register("CrowShell.LetGoTest").unwrap();
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::LayeredPopup, // created hidden, and stays so
            width_dips: 400.0,
            height_dips: 300.0,
            no_redirection_bitmap: false,
        };
        let got = std::rc::Rc::new(std::cell::Cell::new(None));
        let owner = Window::create(&class, &opts, Box::new(Owner(got.clone()))).unwrap();
        owner.win().clip_children();
        let colors = Colors {
            back: 0,
            text: 0x00FF_FFFF,
        };
        let mut host = Host::new(owner.win(), crate::msg::WM_APP + 77, colors).unwrap();
        host.place(0, 0, 400, 300);
        let ticket = host.ask(&font, h);
        let until = Instant::now() + Duration::from_secs(10);
        while got.get().is_none() && Instant::now() < until {
            let _ = crate::msg::handle_waiting();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(got.get(), Some((ticket as usize, 1)), "shown");
        assert!(host.arrived(ticket as usize, true));
        let start = Instant::now();
        host.let_go(Duration::from_secs(3));
        let took = start.elapsed();
        let moved = dir.join("moved.ttf");
        let renamed = std::fs::rename(&font, &moved);
        // Shown again, and the window closed: as soon.
        got.set(None);
        let ticket = host.ask(&moved, h);
        let until = Instant::now() + Duration::from_secs(10);
        while got.get().is_none() && Instant::now() < until {
            let _ = crate::msg::handle_waiting();
            std::thread::sleep(Duration::from_millis(20));
        }
        let shown_again = got.get() == Some((ticket as usize, 1));
        host.arrived(ticket as usize, true);
        let start = Instant::now();
        drop(host);
        let closing = start.elapsed();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(took < Duration::from_secs(1), "{took:?}");
        renamed.unwrap();
        assert!(shown_again);
        assert!(closing < Duration::from_millis(400), "{closing:?}");
    }
}
