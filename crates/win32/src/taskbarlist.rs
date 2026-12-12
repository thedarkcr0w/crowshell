//! What apps put on their taskbar buttons through `ITaskbarList3`: progress, a little icon in
//! the corner, and buttons in the window's preview. Received only while Explorer is not the
//! shell, by a window that is never seen, on the tray host's thread ([`crate::trayhost`]).
//!
//! `ITaskbarList3` is documented; what it sends to the taskbar is not. It finds the taskbar's
//! list through the window property `TaskbandHWND` of the `Shell_TrayWnd` that `FindWindow`
//! returns, which is the tray host's own window, and sends that window messages from `WM_USER`
//! on. The numbers are in ManagedShell (Apache-2.0, `TasksService.cs`, read for the facts) and
//! were checked on Windows 11 26200 by logging what arrives
//! (`what_an_app_says_arrives`, on a desktop of its own). No undocumented function is called,
//! and nothing is written into another process: a property is set on a window of this one.
//!
//! What arrives is another program's word, so everything is checked: the window has to be one,
//! icons are copied (which fails for what is none), and the lists of buttons are copied out of
//! the shared memory, up to a limit, before they are looked at. At worst a button looks wrong.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-itaskbarlist3>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/ns-shobjidl_core-thumbbutton>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shlwapi/nf-shlwapi-shlockshared>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/taskbar-extensions>

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
use windows::Win32::UI::Shell::{
    self as ui_shell, ITaskbarList3, SHLockShared, SHUnlockShared, TBPF_ERROR, TBPF_INDETERMINATE,
    TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED, THUMBBUTTON, TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CopyIcon, CreateWindowExW, DefWindowProcW, DestroyIcon, HICON, HWND_MESSAGE, RegisterClassExW,
    RemovePropW, SetPropW, WM_COMMAND, WM_USER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

use crate::icon::Icon;
use crate::shell::Bgra;
use crate::{Hwnd, Win};

// Messages from `ITaskbarList3`, after WM_USER. `wparam` is the window they are about.
/// `lparam`: 0 to 65534.
const PROGRESS_VALUE: u32 = 64;
/// `lparam`: a `TBPFLAG`.
const PROGRESS_STATE: u32 = 65;
/// `lparam`: a shared list of buttons.
const ADD_BUTTONS: u32 = 76;
const UPDATE_BUTTONS: u32 = 77;
/// `lparam`: shared, an image list as `ImageList_Write` writes it.
const BUTTON_IMAGES: u32 = 78;
/// `lparam`: an icon, or 0.
const OVERLAY: u32 = 79;

/// Not a number but a name: what Windows tells shells of, which `AddTab` and `DeleteTab` send
/// as well, `lparam` being the window. (Electron's `skipTaskbar` is one of those who do.)
const SHELL: &str = "SHELLHOOK";
const WINDOW_CREATED: usize = 1;
const WINDOW_DESTROYED: usize = 2;

const FULL: f32 = 65534.0;
/// As many buttons as Windows takes.
const MAX_BUTTONS: usize = 7;
/// The size of a `THUMBBUTTON` as it is sent: with a 32-bit icon handle.
const BUTTON: usize = 540;
/// Windows with something on their button, at most.
const MAX_WINDOWS: usize = 200;
/// Of what is shared, no more is read.
const MAX_SHARED: usize = 1 << 20;

/// How far something is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Progress {
    #[default]
    None,
    /// It goes on, but nobody knows for how long.
    Unknown,
    Normal(f32),
    Paused(f32),
    Error(f32),
}

impl Progress {
    fn of(state: u32, value: u16) -> Self {
        let at = (f32::from(value) / FULL).min(1.0);
        // The flags of TBPFLAG, the more urgent first.
        match state {
            s if s & 4 != 0 => Progress::Error(at),
            s if s & 8 != 0 => Progress::Paused(at),
            s if s & 2 != 0 => Progress::Normal(at),
            s if s & 1 != 0 => Progress::Unknown,
            _ => Progress::None,
        }
    }

    /// Which of the windows of an app is shown on its one button.
    pub fn urgency(self) -> u8 {
        match self {
            Progress::None => 0,
            Progress::Unknown => 1,
            Progress::Normal(_) => 2,
            Progress::Paused(_) => 3,
            Progress::Error(_) => 4,
        }
    }
}

/// What a window has on its button.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mark {
    pub progress: Progress,
    /// The little icon, by a number that changes with it; 0 for none.
    pub overlay: u64,
    /// It has buttons for its preview.
    pub buttons: bool,
    /// It wants no button.
    pub hidden: bool,
}

/// What to draw on a button of the preview.
pub enum Face {
    Icon(Icon),
    Picture(Bgra),
    None,
}

/// A button for the preview.
pub struct ThumbButton {
    pub id: u32,
    pub tip: String,
    pub enabled: bool,
    /// It only shows something.
    pub only_shows: bool,
    /// The preview goes when it is clicked.
    pub dismisses: bool,
    pub face: Face,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Button {
    id: u32,
    image: Option<u32>,
    /// Our copy, 0 for none.
    icon: isize,
    tip: String,
    flags: u32,
}

const THBF_DISABLED: u32 = 1;
const THBF_DISMISS: u32 = 2;
const THBF_HIDDEN: u32 = 8;
const THBF_ONLY_SHOWS: u32 = 0x10;

#[derive(Default)]
struct Entry {
    value: u16,
    state: u32,
    /// Our copy, 0 for none; and its number.
    overlay: isize,
    overlay_no: u64,
    /// It wants no button.
    hidden: bool,
    buttons: Vec<Button>,
    images: Vec<Bgra>,
}

fn drop_icon(h: isize) {
    if h != 0 {
        // SAFETY: our own copy from CopyIcon, destroyed once.
        let _ = unsafe { DestroyIcon(HICON(h as *mut _)) };
    }
}

/// A copy of an icon that is ours; 0 when it is none.
fn copy_icon(h: isize) -> isize {
    if h == 0 {
        return 0;
    }
    // SAFETY: HICONs are handles of the session; what is none fails here.
    unsafe { CopyIcon(HICON(h as *mut _)) }.map_or(0, |c| c.0 as isize)
}

impl Drop for Entry {
    fn drop(&mut self) {
        drop_icon(self.overlay);
        for b in &self.buttons {
            drop_icon(b.icon);
        }
    }
}

#[derive(Default)]
struct State {
    windows: std::collections::HashMap<isize, Entry>,
    next: u64,
    notify: Option<(Win, u32)>,
}

type Shared = Arc<Mutex<State>>;

thread_local! {
    static CTX: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

/// The receiving end. Its window belongs to the thread that made it and goes with that.
#[derive(Clone)]
pub struct Marks {
    shared: Shared,
    list: isize,
    tray: isize,
}

/// A message for the dock about a window's button: `wparam` is this, `lparam` the window.
pub const MARKED: usize = 2;

impl Marks {
    /// Makes the window, on a thread with a message loop. `tray` is the thread's
    /// `Shell_TrayWnd`.
    pub(crate) fn start(tray: HWND, notify: Option<(Win, u32)>) -> crate::Result<Self> {
        let shared: Shared = Arc::new(Mutex::new(State {
            notify,
            ..State::default()
        }));
        let class = w!("CrowShell.TaskList");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            lpszClassName: class,
            ..Default::default()
        };
        // SAFETY: the structure is complete; a second registration fails harmlessly. The
        // window is for messages only.
        let list = unsafe {
            RegisterClassExW(&wc);
            CreateWindowExW(
                Default::default(),
                class,
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )?
        };
        CTX.with(|c| *c.borrow_mut() = Some(shared.clone()));
        Ok(Self {
            shared,
            list: list.0 as isize,
            tray: tray.0 as isize,
        })
    }

    /// Lets apps find the window, or not (while Explorer is the shell).
    pub fn listen(&self, on: bool) {
        let name = w!("TaskbandHWND");
        // SAFETY: a property of a window of this process, whose value is a plain handle.
        unsafe {
            if on {
                let list = HANDLE(self.list as *mut _);
                let _ = SetPropW(HWND(self.tray as *mut _), name, Some(list));
            } else {
                let _ = RemovePropW(HWND(self.tray as *mut _), name);
            }
        }
        if !on && let Ok(mut st) = self.shared.lock() {
            st.windows.clear();
        }
    }

    /// Forgets windows that are gone.
    pub fn forget_dead(&self) {
        if let Ok(mut st) = self.shared.lock() {
            st.windows.retain(|h, _| Hwnd::from_isize(*h).is_window());
        }
    }

    /// What a window has on its button.
    pub fn of(&self, h: Hwnd) -> Mark {
        let Ok(st) = self.shared.lock() else {
            return Mark::default();
        };
        let Some(e) = st.windows.get(&(h.raw().0 as isize)) else {
            return Mark::default();
        };
        Mark {
            progress: Progress::of(e.state, e.value),
            overlay: if e.overlay == 0 { 0 } else { e.overlay_no },
            buttons: e.buttons.iter().any(|b| b.flags & THBF_HIDDEN == 0),
            hidden: e.hidden,
        }
    }

    /// The windows that want no button.
    pub fn hidden(&self) -> std::collections::HashSet<Hwnd> {
        let Ok(st) = self.shared.lock() else {
            return Default::default();
        };
        let all = st.windows.iter().filter(|(_, e)| e.hidden);
        all.map(|(h, _)| Hwnd::from_isize(*h)).collect()
    }

    /// The window is gone from the screen: when it comes back, it has a button, as on
    /// Windows' taskbar.
    pub fn forget_hidden(&self, h: Hwnd) {
        if let Ok(mut st) = self.shared.lock()
            && let Some(e) = st.windows.get_mut(&(h.raw().0 as isize))
        {
            e.hidden = false;
        }
    }

    /// The little icon of a window's button (locked meanwhile).
    pub fn with_overlay<R>(&self, h: Hwnd, f: impl FnOnce(&Icon) -> R) -> Option<R> {
        let st = self.shared.lock().ok()?;
        let e = st.windows.get(&(h.raw().0 as isize))?;
        let icon = e.overlay;
        (icon != 0).then(|| f(&Icon::borrowed(HICON(icon as *mut _))))
    }

    /// The buttons for a window's preview, those that are shown.
    pub fn buttons(&self, h: Hwnd) -> Vec<ThumbButton> {
        let Ok(st) = self.shared.lock() else {
            return Vec::new();
        };
        let Some(e) = st.windows.get(&(h.raw().0 as isize)) else {
            return Vec::new();
        };
        let shown = e.buttons.iter().filter(|b| b.flags & THBF_HIDDEN == 0);
        shown
            .map(|b| ThumbButton {
                id: b.id,
                tip: b.tip.clone(),
                enabled: b.flags & THBF_DISABLED == 0,
                only_shows: b.flags & THBF_ONLY_SHOWS != 0,
                dismisses: b.flags & THBF_DISMISS != 0,
                face: match (copy_icon(b.icon), b.image) {
                    (0, Some(i)) => e
                        .images
                        .get(i as usize)
                        .map_or(Face::None, |p| Face::Picture(p.clone())),
                    (0, None) => Face::None,
                    (icon, _) => Face::Icon(Icon::owned(HICON(icon as *mut _))),
                },
            })
            .collect()
    }
}

/// Shows on a window's own taskbar button how far something is: Explorer's, or the dock's.
pub struct Reporter {
    list: ITaskbarList3,
    win: Win,
    last: Progress,
}

impl Reporter {
    /// On the window's thread, which has a COM apartment.
    pub fn new(win: Win) -> crate::Result<Self> {
        // SAFETY: COM is initialized on this thread; the object stays on it.
        let list: ITaskbarList3 = unsafe {
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            list.HrInit()?;
            list
        };
        Ok(Self {
            list,
            win,
            last: Progress::None,
        })
    }

    pub fn show(&mut self, p: Progress) {
        if core::mem::replace(&mut self.last, p) == p {
            return;
        }
        let (state, at) = match p {
            Progress::None => (TBPF_NOPROGRESS, None),
            Progress::Unknown => (TBPF_INDETERMINATE, None),
            Progress::Normal(v) => (TBPF_NORMAL, Some(v)),
            Progress::Paused(v) => (TBPF_PAUSED, Some(v)),
            Progress::Error(v) => (TBPF_ERROR, Some(v)),
        };
        let h = self.win.hwnd().raw();
        // SAFETY: our own window; plain values. No taskbar, no matter.
        unsafe {
            if let Some(v) = at {
                let _ = self.list.SetProgressValue(h, (v * 1000.0) as u64, 1000);
            }
            let _ = self.list.SetProgressState(h, state);
        }
    }
}

/// A button for a window's own preview ([`ThumbBar`]).
pub struct Thumb<'a> {
    pub id: u32,
    pub icon: &'a Icon,
    pub tip: &'a str,
    pub enabled: bool,
}

/// Buttons in a window's own preview on the taskbar (Explorer's, or the dock's), as Windows
/// Media Player had them. Made after the window was told `TaskbarButtonCreated`, and again
/// when it is told so again. A click comes as `WM_COMMAND` ([`clicked`]).
/// <https://learn.microsoft.com/en-us/windows/win32/shell/taskbar-extensions#thumbnail-toolbars>
pub struct ThumbBar {
    list: ITaskbarList3,
    win: Win,
    /// What was shown last: ids, icons, tips, whether enabled.
    shown: Option<Vec<(u32, isize, String, bool)>>,
}

impl ThumbBar {
    /// On the window's thread, which has a COM apartment.
    pub fn new(win: Win) -> crate::Result<Self> {
        // SAFETY: COM is initialized on this thread; the object stays on it.
        let list: ITaskbarList3 = unsafe {
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            list.HrInit()?;
            list
        };
        Ok(Self {
            list,
            win,
            shown: None,
        })
    }

    /// Shows the buttons: at most seven, and always as many as the first time (Windows keeps
    /// their places). The icons are copied by the taskbar.
    pub fn show(&mut self, buttons: &[Thumb<'_>]) -> crate::Result<()> {
        let now: Vec<_> = buttons
            .iter()
            .take(MAX_BUTTONS)
            .map(|b| (b.id, b.icon.raw().0 as isize, b.tip.to_string(), b.enabled))
            .collect();
        if self.shown.as_ref() == Some(&now) {
            return Ok(());
        }
        let all: Vec<THUMBBUTTON> = buttons
            .iter()
            .take(MAX_BUTTONS)
            .map(|b| {
                let mut t = THUMBBUTTON {
                    dwMask: ui_shell::THB_ICON | ui_shell::THB_TOOLTIP | ui_shell::THB_FLAGS,
                    iId: b.id,
                    hIcon: b.icon.raw(),
                    dwFlags: match b.enabled {
                        true => ui_shell::THBF_ENABLED,
                        false => ui_shell::THBF_DISABLED,
                    },
                    ..Default::default()
                };
                let tip: Vec<u16> = b.tip.encode_utf16().take(t.szTip.len() - 1).collect();
                t.szTip[..tip.len()].copy_from_slice(&tip);
                t
            })
            .collect();
        let h = self.win.hwnd().raw();
        // SAFETY: our own window; the buttons are read during the call.
        unsafe {
            match self.shown {
                None => self.list.ThumbBarAddButtons(h, &all)?,
                Some(_) => self.list.ThumbBarUpdateButtons(h, &all)?,
            }
        }
        self.shown = Some(now);
        Ok(())
    }
}

const THBN_CLICKED: usize = 0x1800;

/// Which button of a window's preview was clicked, if the message says one was.
pub fn clicked(m: &crate::Msg) -> Option<u32> {
    let ours = m.id == WM_COMMAND && m.wparam >> 16 & 0xFFFF == THBN_CLICKED;
    ours.then_some((m.wparam & 0xFFFF) as u32)
}

/// Tells a window that its button was clicked, as the taskbar does.
/// <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-itaskbarlist3-thumbbaraddbuttons>
pub fn press(h: Hwnd, id: u32) {
    h.allow_foreground();
    h.post(WM_COMMAND, THBN_CLICKED << 16 | (id as usize & 0xFFFF), 0);
}

/// Tells a window that it has a button on the taskbar now, which apps wait for before they
/// put anything on it.
pub fn button_created(h: Hwnd) {
    use std::sync::OnceLock;
    static MSG: OnceLock<u32> = OnceLock::new();
    let msg = *MSG.get_or_init(|| crate::msg::register("TaskbarButtonCreated"));
    if msg != 0 {
        h.post(msg, 0, 0);
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(wp.0, WINDOW_CREATED | WINDOW_DESTROYED) && msg == shell_message() {
        if let Some(shared) = CTX.with(|c| c.borrow().clone()) {
            hid(&shared, lp.0, wp.0 == WINDOW_DESTROYED);
        }
        return LRESULT(0);
    }
    let n = msg.wrapping_sub(WM_USER);
    if matches!(
        n,
        PROGRESS_VALUE | PROGRESS_STATE | ADD_BUTTONS | UPDATE_BUTTONS | BUTTON_IMAGES | OVERLAY
    ) {
        if let Some(shared) = CTX.with(|c| c.borrow().clone()) {
            received(&shared, n, wp.0 as isize, lp.0);
        }
        return LRESULT(0);
    }
    // SAFETY: default handling, with the arguments as they came.
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn shell_message() -> u32 {
    static MSG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MSG.get_or_init(|| crate::msg::register(SHELL))
}

/// A window wants no button, or one after all.
fn hid(shared: &Shared, hwnd: isize, hidden: bool) {
    if !Hwnd::from_isize(hwnd).is_window() {
        return;
    }
    let Ok(mut st) = shared.lock() else { return };
    let known = st.windows.contains_key(&hwnd);
    if !known && (!hidden || st.windows.len() >= MAX_WINDOWS) {
        return;
    }
    let e = st.windows.entry(hwnd).or_default();
    let news = core::mem::replace(&mut e.hidden, hidden) != hidden;
    if let (true, Some((win, m))) = (news, st.notify) {
        win.post(m, MARKED, hwnd);
    }
}

fn received(shared: &Shared, msg: u32, hwnd: isize, l: isize) {
    let window = Hwnd::from_isize(hwnd);
    if !window.is_window() {
        return;
    }
    // Before the lock: this waits for nothing, but it may take a moment.
    let data = match msg {
        ADD_BUTTONS | UPDATE_BUTTONS | BUTTON_IMAGES => {
            read_shared(l, window.process_id().unwrap_or(0)).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let Ok(mut st) = shared.lock() else { return };
    if st.windows.len() >= MAX_WINDOWS {
        st.windows.retain(|h, _| Hwnd::from_isize(*h).is_window());
        if st.windows.len() >= MAX_WINDOWS {
            return;
        }
    }
    st.next += 1;
    let stamp = st.next;
    let e = st.windows.entry(hwnd).or_default();
    let shown = |e: &Entry| match Progress::of(e.state, e.value) {
        Progress::Normal(v) => (1, (v * 200.0) as i32),
        Progress::Paused(v) => (2, (v * 200.0) as i32),
        Progress::Error(v) => (3, (v * 200.0) as i32),
        Progress::Unknown => (4, 0),
        Progress::None => (0, 0),
    };
    let before = shown(e);
    let news = match msg {
        PROGRESS_VALUE => {
            e.value = l.clamp(0, FULL as isize) as u16;
            // A value without a state means the normal one, as documented.
            if e.state & (2 | 4 | 8) == 0 {
                e.state = 2;
            }
            shown(e) != before
        }
        PROGRESS_STATE => {
            e.state = l as u32;
            if e.state == 0 {
                e.value = 0;
            }
            shown(e) != before
        }
        OVERLAY => {
            let old = core::mem::replace(&mut e.overlay, copy_icon(l));
            drop_icon(old);
            e.overlay_no = stamp;
            // Some say again and again that there is none.
            old != 0 || e.overlay != 0
        }
        ADD_BUTTONS | UPDATE_BUTTONS => {
            for (mask, b) in parse_buttons(&data) {
                take_button(&mut e.buttons, mask, b, msg == ADD_BUTTONS);
            }
            true
        }
        BUTTON_IMAGES => {
            e.images = parse_images(&data).unwrap_or_default();
            true
        }
        _ => false,
    };
    if let (true, Some((win, m))) = (news, st.notify) {
        win.post(m, MARKED, hwnd);
    }
}

// The fields of a button that are filled in (THUMBBUTTONMASK).
const THB_BITMAP: u32 = 1;
const THB_ICON: u32 = 2;
const THB_TOOLTIP: u32 = 4;
const THB_FLAGS: u32 = 8;

/// Adds a button, or changes one.
fn take_button(all: &mut Vec<Button>, mask: u32, new: Button, add: bool) {
    let at = all.iter().position(|b| b.id == new.id);
    let b = match at {
        Some(i) => &mut all[i],
        None if add && all.len() < MAX_BUTTONS => {
            all.push(Button {
                id: new.id,
                ..Default::default()
            });
            let last = all.len() - 1;
            &mut all[last]
        }
        None => return,
    };
    if mask & THB_BITMAP != 0 {
        b.image = new.image;
        drop_icon(core::mem::take(&mut b.icon));
    }
    if mask & THB_ICON != 0 {
        drop_icon(core::mem::replace(&mut b.icon, copy_icon(new.icon)));
    }
    if mask & THB_TOOLTIP != 0 {
        b.tip = new.tip;
    }
    if mask & THB_FLAGS != 0 {
        b.flags = new.flags;
    }
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

/// The buttons in a list: how many, then each with a mask of what is filled in. Their icons
/// are still the sender's.
fn parse_buttons(b: &[u8]) -> Vec<(u32, Button)> {
    let n = u32_at(b, 0).unwrap_or(0) as usize;
    (0..n.min(MAX_BUTTONS))
        .map_while(|i| {
            let b = b.get(4 + i * BUTTON..4 + (i + 1) * BUTTON)?;
            let tip: Vec<u16> = (0..260)
                .map_while(|c| u16_at(b, 16 + c * 2))
                .take_while(|c| *c != 0)
                .collect();
            let button = Button {
                id: u32_at(b, 4)?,
                image: u32_at(b, 8),
                icon: u32_at(b, 12)? as i32 as isize,
                tip: String::from_utf16_lossy(&tip),
                flags: u32_at(b, 536)?,
            };
            Some((u32_at(b, 0)?, button))
        })
        .collect()
}

/// The pictures of an image list as `ImageList_Write` writes it, after its length: those of
/// 32 bits a pixel, which is what there is today. Read by ourselves, as it is another
/// program's.
fn parse_images(b: &[u8]) -> Option<Vec<Bgra>> {
    const HEAD: usize = 4;
    const BITMAP: usize = HEAD + 28;
    let b16 = |at| u16_at(b, at).map(usize::from);
    if b.get(HEAD..HEAD + 2)? != b"IL" || b.get(BITMAP..BITMAP + 2)? != b"BM" {
        return None;
    }
    let (count, cx, cy) = (b16(HEAD + 4)?, b16(HEAD + 10)?, b16(HEAD + 12)?);
    let pixels = BITMAP + u32_at(b, BITMAP + 10)? as usize;
    let (w, h) = (
        u32_at(b, BITMAP + 18)? as usize,
        u32_at(b, BITMAP + 22)? as usize,
    );
    let (bits, packed) = (b16(BITMAP + 28)?, u32_at(b, BITMAP + 30)?);
    let sane = bits == 32
        && packed == 0
        && (1..=64).contains(&cx)
        && (1..=64).contains(&cy)
        && count <= 64
        && (cx..=1024).contains(&w)
        && (cy..=4096).contains(&h);
    if !sane {
        return None;
    }
    let columns = w / cx;
    (0..count)
        .map(|i| {
            let (left, top) = (i % columns * cx, i / columns * cy);
            let mut data = Vec::with_capacity(cx * cy * 4);
            for y in top..top + cy {
                // The rows are from the bottom up.
                let row = h.checked_sub(y + 1)?;
                let at = pixels + (row * w + left) * 4;
                for p in b.get(at..at + cx * 4)?.as_chunks::<4>().0 {
                    let a = u16::from(p[3]);
                    let times = |v: u8| (u16::from(v) * a / 255) as u8;
                    data.extend([times(p[0]), times(p[1]), times(p[2]), p[3]]);
                }
            }
            Some(Bgra {
                width: cx as u32,
                height: cy as u32,
                data,
            })
        })
        .collect()
}

/// A copy of what a process shared, up to [`MAX_SHARED`] bytes.
fn read_shared(handle: isize, pid: u32) -> Option<Vec<u8>> {
    // Tried on Windows 11: what `SHAllocShared` gives out are atoms. SHLockShared takes other
    // values for memory of this process when the sender is this process, and crashes.
    // SAFETY: no arguments.
    let own = unsafe { GetCurrentProcessId() };
    if !(0xC000..=0xFFFF).contains(&handle) || pid == 0 || pid == own {
        return None;
    }
    // SAFETY: SHLockShared fails for what is no shared memory of another process. What it
    // returns is mapped until SHUnlockShared; how much of it there is, is asked, and it is
    // read by ReadProcessMemory, which fails instead of faulting. The buffer has the size
    // passed.
    unsafe {
        let p = SHLockShared(HANDLE(handle as *mut _), pid);
        if p.is_null() {
            return None;
        }
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let got = VirtualQuery(Some(p), &mut info, size_of::<MEMORY_BASIC_INFORMATION>());
        let end = info.BaseAddress as usize + info.RegionSize;
        let len = end.saturating_sub(p as usize).min(MAX_SHARED);
        let mut data = vec![0u8; if got == 0 { 0 } else { len }];
        let mut read = 0usize;
        let ok = ReadProcessMemory(
            GetCurrentProcess(),
            p,
            data.as_mut_ptr().cast(),
            data.len(),
            Some(&mut read),
        );
        let _ = SHUnlockShared(p);
        data.truncate(read);
        ok.is_ok().then_some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_button_says_it_was_clicked() {
        let m = |id, wparam| crate::Msg {
            id,
            wparam,
            lparam: 0,
        };
        assert_eq!(clicked(&m(WM_COMMAND, 0x1800 << 16 | 3)), Some(3));
        assert_eq!(clicked(&m(WM_COMMAND, 3)), None);
        assert_eq!(clicked(&m(WM_USER, 0x1800 << 16 | 3)), None);
        // Its picture is an icon of our own.
        let mut px = vec![0u8; 16 * 16 * 4];
        px[..8].copy_from_slice(&[128, 128, 128, 128, 255, 255, 255, 255]);
        assert!(Icon::from_pixels(16, 16, &px).is_some());
        assert!(Icon::from_pixels(16, 15, &px).is_none());
        assert!(Icon::from_pixels(0, 0, &[]).is_none());
    }

    fn list(buttons: &[(u32, u32, &str, u32)]) -> Vec<u8> {
        let mut b = (buttons.len() as u32).to_le_bytes().to_vec();
        for (mask, id, tip, flags) in buttons {
            let at = b.len();
            b.resize(at + BUTTON, 0);
            b[at..at + 4].copy_from_slice(&mask.to_le_bytes());
            b[at + 4..at + 8].copy_from_slice(&id.to_le_bytes());
            for (i, u) in tip.encode_utf16().enumerate() {
                let t = at + 16 + i * 2;
                b[t..t + 2].copy_from_slice(&u.to_le_bytes());
            }
            b[at + 536..at + 540].copy_from_slice(&flags.to_le_bytes());
        }
        b
    }

    #[test]
    fn buttons_are_added_and_changed() {
        let mut all = Vec::new();
        for (m, b) in parse_buttons(&list(&[(0xE, 100, "Play", 0), (0xE, 101, "Next", 1)])) {
            take_button(&mut all, m, b, true);
        }
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].tip.as_str(), all[1].flags), ("Play", 1));
        for (m, b) in parse_buttons(&list(&[
            (THB_TOOLTIP, 100, "Pause", 9),
            (0xE, 102, "Nobody's", 0),
        ])) {
            take_button(&mut all, m, b, false);
        }
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].tip.as_str(), all[0].flags), ("Pause", 0));
    }

    #[test]
    fn what_is_cut_short_or_nonsense_is_left() {
        let b = list(&[(0xE, 1, "a", 0), (0xE, 2, "b", 0)]);
        assert_eq!(parse_buttons(&b[..4 + BUTTON + 100]).len(), 1);
        assert!(parse_buttons(&b[..3]).is_empty());
        assert!(parse_buttons(&[0xFF; 64]).is_empty());
        let mut many = list(&[(0xE, 1, "a", 0)]);
        many[0] = 200;
        assert_eq!(parse_buttons(&many).len(), 1);
        assert!(parse_images(&b).is_none() && parse_images(&[]).is_none());
        for handle in [0, 1, -1, 4096, 0xC001, 0x1234_5678] {
            for pid in [0, 4, std::process::id()] {
                assert!(read_shared(handle, pid).is_none());
            }
        }
    }

    /// Whatever a program sends.
    #[test]
    fn what_programs_send_does_no_harm() {
        let b = list(&[(0xE, 1, "a", 0), (0xE, 2, "b", 0)]);
        let mut images = vec![0u8; 4];
        images.extend(b"IL");
        for v in [0x0101u16, 2, 4, 4, 2, 2] {
            images.extend(v.to_le_bytes());
        }
        images.resize(32, 0xFF);
        images.extend(b"BM");
        for v in [54u32, 0, 54, 40, 8, 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            images.extend(v.to_le_bytes());
        }
        images.resize(images.len() + 64, 0);
        assert!(parse_images(&images).is_some());
        crate::fuzz::feed(800, &[&b, &images], |b| {
            let _ = (parse_buttons(b), parse_images(b));
        });
    }

    #[test]
    fn pictures_of_a_list_are_taken_apart() {
        // Two pictures of 2 x 2, in a bitmap of 8 x 2.
        let mut b = vec![0u8; 4];
        b.extend(b"IL");
        for v in [0x0101u16, 2, 4, 4, 2, 2] {
            b.extend(v.to_le_bytes());
        }
        b.extend([0xFF; 4]);
        b.extend(0x20u16.to_le_bytes());
        b.extend([0xFF; 8]);
        b.extend(b"BM");
        b.extend(54u32.to_le_bytes());
        b.extend([0; 4]);
        b.extend(54u32.to_le_bytes());
        for v in [40u32, 8, 2] {
            b.extend(v.to_le_bytes());
        }
        b.extend(1u16.to_le_bytes());
        b.extend(32u16.to_le_bytes());
        b.extend([0; 24]);
        for y in 0..2u8 {
            for x in 0..8u8 {
                b.extend([x, 0, y, 255]);
            }
        }
        let p = parse_images(&b).unwrap();
        assert_eq!(p.len(), 2);
        // The second one's top row is the last row of the file.
        assert_eq!(&p[1].data[..8], &[2, 0, 1, 255, 3, 0, 1, 255]);
        b.truncate(b.len() - 20);
        assert!(parse_images(&b).is_none());
    }

    #[test]
    fn progress_is_the_most_urgent() {
        assert_eq!(Progress::of(0, 100), Progress::None);
        assert_eq!(Progress::of(1, 0), Progress::Unknown);
        assert_eq!(Progress::of(2, 65534), Progress::Normal(1.0));
        assert_eq!(Progress::of(8 | 2, 0), Progress::Paused(0.0));
        assert!(Progress::of(4, 9).urgency() > Progress::of(8, 9).urgency());
    }

    /// A real `ITaskbarList3` talks to a list of ours. On a desktop of its own, which is never
    /// shown: windows there find no others, and are found by none.
    #[test]
    #[ignore = "makes a desktop of its own (never seen)"]
    fn what_an_app_says_arrives() {
        use windows::Win32::Foundation::GENERIC_ALL;
        use windows::Win32::System::StationsAndDesktops::{
            CloseDesktop, CreateDesktopW, SetThreadDesktop,
        };
        use windows::Win32::UI::Shell::{THB_FLAGS, THB_ICON, THB_TOOLTIP, THUMBBUTTON};
        use windows::Win32::UI::WindowsAndMessaging::{IDI_WARNING, LoadIconW, WS_POPUP};
        let there = std::thread::spawn(|| {
            // SAFETY: a desktop of our own, used by this thread only; windows of static
            // classes; a COM object of this thread; every pointer outlives its call.
            unsafe {
                let desk = CreateDesktopW(
                    w!("CrowShell.Test"),
                    None,
                    None,
                    Default::default(),
                    GENERIC_ALL.0,
                    None,
                )
                .unwrap();
                SetThreadDesktop(desk).unwrap();
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wndproc),
                    lpszClassName: w!("Shell_TrayWnd"),
                    ..Default::default()
                };
                RegisterClassExW(&wc);
                let window = || {
                    CreateWindowExW(
                        Default::default(),
                        w!("Shell_TrayWnd"),
                        PCWSTR::null(),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        None,
                        None,
                    )
                    .unwrap()
                };
                let app = window();
                let tray = window(); // the one on top
                let marks = Marks::start(tray, None).unwrap();
                marks.listen(true);
                let _com = crate::com::init_sta();
                let list: ITaskbarList3 =
                    CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).unwrap();
                list.HrInit().unwrap();
                let h = Hwnd::from_raw(app);
                // Progress is posted.
                let wait = || {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    assert!(crate::msg::handle_waiting().is_none());
                };
                assert_eq!(marks.of(h), Mark::default());
                list.DeleteTab(app).unwrap();
                assert!(marks.of(h).hidden && marks.hidden().contains(&h));
                list.AddTab(app).unwrap();
                assert!(!marks.of(h).hidden && marks.hidden().is_empty());
                list.DeleteTab(app).unwrap();
                marks.forget_hidden(h);
                assert_eq!(marks.of(h), Mark::default());
                list.SetProgressValue(app, 1, 2).unwrap();
                wait();
                assert_eq!(marks.of(h).progress, Progress::Normal(32767.0 / FULL));
                list.SetProgressState(app, TBPF_PAUSED).unwrap();
                wait();
                assert_eq!(marks.of(h).progress.urgency(), 3);
                let icon = LoadIconW(None, IDI_WARNING).unwrap();
                list.SetOverlayIcon(app, icon, w!("3 unread")).unwrap();
                wait();
                assert!(marks.of(h).overlay != 0);
                assert!(marks.with_overlay(h, |_| ()).is_some());
                let mut b = THUMBBUTTON {
                    dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                    iId: 7,
                    hIcon: icon,
                    ..Default::default()
                };
                for (i, c) in "Play".encode_utf16().enumerate() {
                    b.szTip[i] = c;
                }
                // Buttons of this very process are not read (see `read_shared`).
                list.ThumbBarAddButtons(app, &[b]).unwrap();
                assert!(marks.buttons(h).is_empty());
                list.SetOverlayIcon(app, HICON::default(), PCWSTR::null())
                    .unwrap();
                wait();
                assert_eq!(marks.of(h).overlay, 0);
                let _ = CloseDesktop(desk);
            }
        });
        there.join().unwrap();
    }
}
