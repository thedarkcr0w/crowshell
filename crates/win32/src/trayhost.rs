//! Tray host: receives apps' notification-area icons so the dock can show them and their own
//! menus (ADR-0004; experimental, behind the `dock.tray_host` setting, off by default).
//!
//! A thread owns a hidden top-level window of class `Shell_TrayWnd` kept at the top of the
//! topmost band, so `Shell_NotifyIcon` finds it before Explorer's. Notify-icon messages are
//! handled here and not forwarded: Explorer passes them on to the window `FindWindow` returns,
//! which is this one, so forwarding them loops. When the host stops, the `TaskbarCreated`
//! broadcast makes apps add their icons to Explorer again. Appbar and other messages are
//! forwarded unchanged, and a message that comes back while forwarding is never forwarded
//! again. Clicks from the dock go to the app as the callback messages documented for
//! `NOTIFYICONDATAW`.
//!
//! The `WM_COPYDATA` payload layouts are not documented by Microsoft; they are taken from
//! ManagedShell (`TrayService.cs`, `NativeMethods.Shell32.cs`) and checked against `cbData`
//! before every read. See ADR-0004 for sources.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shell_notifyiconw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-notifyicondataw>
//! - <https://learn.microsoft.com/en-us/windows/win32/shell/taskbar#taskbar-creation-notification>
//! - <https://learn.microsoft.com/en-us/windows/win32/dataxchg/wm-copydata>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-allowsetforegroundwindow>

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CopyIcon, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DispatchMessageW, EVENT_SYSTEM_FOREGROUND, FindWindowW, GetCursorPos, GetMessageW, HICON,
    HWND_BROADCAST, HWND_TOPMOST, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SMTO_ABORTIFHUNG, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SendNotifyMessageW, SetWindowPos,
    TranslateMessage, WINEVENT_OUTOFCONTEXT, WM_ACTIVATEAPP, WM_CLOSE, WM_COMMAND, WM_COPYDATA,
    WM_DESTROY, WM_USER, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{GUID, PCWSTR, w};

use crate::taskbarlist::Marks;
use crate::{PxRect, Win};

/// What the user does to an icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Left,
    /// The second click of a double click, after a [`Click::Left`].
    Double,
    Right,
    Middle,
    /// Enter, or the menu key, while the icon was chosen with the keyboard.
    Enter,
    Menu,
}

impl Click {
    /// What an app hears that uses this version of the interface: mouse messages, and since
    /// version 3 what they mean.
    fn events(self, version: u32) -> Vec<u32> {
        const WM_LBUTTONDOWN: u32 = 0x201;
        const WM_LBUTTONUP: u32 = 0x202;
        const WM_LBUTTONDBLCLK: u32 = 0x203;
        const WM_RBUTTONDOWN: u32 = 0x204;
        const WM_RBUTTONUP: u32 = 0x205;
        const WM_MBUTTONDOWN: u32 = 0x207;
        const WM_MBUTTONUP: u32 = 0x208;
        const WM_CONTEXTMENU: u32 = 0x7B;
        let new = version >= 3;
        let (mut events, then) = match self {
            Click::Enter if new => return vec![NIN_KEYSELECT],
            Click::Menu if new => return vec![WM_CONTEXTMENU],
            Click::Left | Click::Enter => (vec![WM_LBUTTONDOWN, WM_LBUTTONUP], NIN_SELECT),
            Click::Double => (vec![WM_LBUTTONDBLCLK, WM_LBUTTONUP], NIN_SELECT),
            Click::Right | Click::Menu => (vec![WM_RBUTTONDOWN, WM_RBUTTONUP], WM_CONTEXTMENU),
            Click::Middle => return vec![WM_MBUTTONDOWN, WM_MBUTTONUP],
        };
        if new {
            events.push(then);
        }
        events
    }
}

/// One icon as the dock sees it.
#[derive(Clone, Debug)]
pub struct HostedIcon {
    /// Stable for the life of the icon.
    pub id: u64,
    pub tip: String,
    pub pid: u32,
    /// Changes when the app changes its picture.
    pub look: u64,
}

/// A message an app shows at its icon (`NIF_INFO`): a notification, in the old way.
#[derive(Clone, Debug)]
pub struct Balloon {
    /// The icon's.
    pub id: u64,
    pub pid: u32,
    pub title: String,
    pub text: String,
}

struct Entry {
    id: u64,
    hwnd: isize,
    uid: u32,
    guid: Option<GUID>,
    callback: u32,
    version: u32,
    tip: String,
    /// Our copy of the app's icon (`CopyIcon`), 0 for none.
    icon: isize,
    look: u64,
    hidden: bool,
    pid: u32,
}

impl Entry {
    fn matches(&self, hwnd: isize, uid: u32, guid: Option<GUID>) -> bool {
        match (guid, self.guid) {
            (Some(a), Some(b)) => a == b,
            _ => self.hwnd == hwnd && self.uid == uid,
        }
    }

    fn set_icon(&mut self, h: isize) {
        if self.icon != 0 {
            // SAFETY: our own copy from CopyIcon, destroyed once.
            let _ = unsafe { DestroyIcon(HICON(self.icon as *mut _)) };
        }
        self.icon = h;
        self.look += 1;
    }
}

#[derive(Default)]
struct State {
    icons: Vec<Entry>,
    next_id: u64,
    balloon: Option<Balloon>,
    /// The dock's background-apps button, answered to icon rectangle queries.
    anchor: Option<PxRect>,
    notify: Option<(Win, u32)>,
}

type Shared = Arc<Mutex<State>>;

struct ThreadCtx {
    shared: Shared,
    own: isize,
    taskbar_created: u32,
}

thread_local! {
    static CTX: RefCell<Option<ThreadCtx>> = const { RefCell::new(None) };
    /// Inside [`forward`]. Explorer sends tray messages on to the window `FindWindow` returns
    /// (this one), so a message arriving now is a bounce and is never forwarded again.
    /// Other messages that arrive meanwhile (another app's, sent while Explorer thinks) are
    /// forwarded as usual: dropping them loses appbar requests.
    static FORWARDING: core::cell::RefCell<Vec<u64>> =
        const { core::cell::RefCell::new(Vec::new()) };
}

/// The running tray host. Dropping it removes the window and hands icons back to Explorer.
pub struct TrayHost {
    shared: Shared,
    window: isize,
    /// What apps put on their taskbar buttons, received on the same thread.
    marks: Option<Marks>,
    thread: Option<std::thread::JoinHandle<()>>,
}

// Messages from shell32 (dwData of WM_COPYDATA); 0 (appbar) and others are forwarded.
const COPYDATA_NOTIFY_ICON: usize = 1;
const COPYDATA_ICON_RECT: usize = 3;

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETFOCUS: u32 = 3;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x1;
const NIF_ICON: u32 = 0x2;
const NIF_TIP: u32 = 0x4;
const NIF_STATE: u32 = 0x8;
const NIF_INFO: u32 = 0x10;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x1;
const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;
const NIN_BALLOONTIMEOUT: u32 = WM_USER + 4;
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;
/// Notification `wparam`: an app shows a message ([`TrayHost::take_balloon`]).
pub const BALLOON: usize = 1;

// Offsets in the notify-icon payload: an 8-byte header (signature, NIM_*), then a
// NOTIFYICONDATAW with 32-bit window and icon handles.
const HEADER: usize = 8;
const N_HWND: usize = 4;
const N_UID: usize = 8;
const N_FLAGS: usize = 12;
const N_CALLBACK: usize = 16;
const N_ICON: usize = 20;
const N_TIP: usize = 24; // 128 UTF-16 units
const N_STATE: usize = 280;
const N_STATE_MASK: usize = 284;
const N_INFO: usize = 288; // 256 UTF-16 units
const N_VERSION: usize = 800;
const N_INFO_TITLE: usize = 804; // 64 UTF-16 units
const N_GUID: usize = 936;

fn rd_u32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// A 32-bit handle value widened as the system does (sign extension).
fn handle(v: u32) -> isize {
    v as i32 as isize
}

fn rd_guid(b: &[u8], at: usize) -> Option<GUID> {
    let s = b.get(at..at + 16)?;
    let g = GUID::from_values(
        u32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        u16::from_le_bytes([s[4], s[5]]),
        u16::from_le_bytes([s[6], s[7]]),
        [s[8], s[9], s[10], s[11], s[12], s[13], s[14], s[15]],
    );
    (g != GUID::zeroed()).then_some(g)
}

fn rd_wstr(b: &[u8], at: usize, units: usize) -> String {
    let end = (at + units * 2).min(b.len());
    let Some(s) = b.get(at..end) else {
        return String::new();
    };
    let w: Vec<u16> = s
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&w)
}

fn makelong(lo: i32, hi: i32) -> isize {
    ((lo as u32 & 0xFFFF) | ((hi as u32 & 0xFFFF) << 16)) as i32 as isize
}

/// Explorer's `Shell_TrayWnd`: the first window of that class not in this process.
fn explorer_tray() -> Option<HWND> {
    crate::taskbar::primary().map(|h| h.raw())
}

/// Moves the host window to the top of the topmost band if `FindWindow` would not return it.
/// Returns whether it had to move.
fn ensure_top(own: isize) -> bool {
    // SAFETY: static class name; null title matches any.
    let first = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok();
    if first.is_some_and(|h| h.0 as isize == own) {
        return false;
    }
    // SAFETY: our own window; z-order only.
    let _ = unsafe {
        SetWindowPos(
            HWND(own as *mut _),
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    true
}

/// The running host's window (0: none), for [`aside`].
static HOST: core::sync::atomic::AtomicIsize = core::sync::atomic::AtomicIsize::new(0);

/// Runs `f` with Explorer's tray as the one `FindWindow` returns. An appbar request of this
/// process that takes a rectangle cannot go through the host: sender and tray window are then
/// the same process, so shell32 passes the rectangle as a plain pointer, and Explorer, which
/// gets it forwarded, cannot read it (it answers yes and does nothing).
pub(crate) fn aside<R>(f: impl FnOnce() -> R) -> R {
    let own = HOST.load(core::sync::atomic::Ordering::SeqCst);
    let (false, Some(tray)) = (own == 0, explorer_tray()) else {
        return f();
    };
    // SAFETY: our own window; z-order only (right below Explorer's tray).
    let _ = unsafe {
        SetWindowPos(
            HWND(own as *mut _),
            Some(tray),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    let r = f();
    ensure_top(own);
    r
}

/// Asks running apps to add their notify icons again (to whichever tray `FindWindow` finds).
/// Used after the host stops, and by `--restore-taskbar` after a crash.
pub fn broadcast_taskbar_created() {
    // SAFETY: a static name; the broadcast carries no pointers and does not wait.
    unsafe {
        let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let _ = SendNotifyMessageW(HWND_BROADCAST, msg, WPARAM(0), LPARAM(0));
    }
}

/// Messages being forwarded at the same time, at most: a safety stop.
const MAX_FORWARDS: usize = 8;

/// Tells a message that bounces back from one that merely arrives meanwhile: the same message
/// with the same contents.
fn message_key(msg: u32, wparam: WPARAM, lparam: LPARAM) -> u64 {
    use core::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (msg, wparam.0).hash(&mut h);
    if msg == WM_COPYDATA {
        // SAFETY: called while handling WM_COPYDATA, for which the system passes a valid
        // COPYDATASTRUCT and data for the duration of the call.
        unsafe {
            let cds = &*(lparam.0 as *const COPYDATASTRUCT);
            cds.dwData.hash(&mut h);
            if !cds.lpData.is_null() {
                core::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
                    .hash(&mut h);
            }
        }
    } else {
        lparam.0.hash(&mut h);
    }
    h.finish()
}

/// Forwards a message to Explorer's tray unchanged and returns its answer.
fn forward(msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let key = message_key(msg, wparam, lparam);
    let target = explorer_tray()?;
    let begin = FORWARDING.with(|f| {
        let mut f = f.borrow_mut();
        let fresh = !f.contains(&key) && f.len() < MAX_FORWARDS;
        if fresh {
            f.push(key);
        }
        fresh
    });
    if !begin {
        return None;
    }
    struct Done(u64);
    impl Drop for Done {
        fn drop(&mut self) {
            FORWARDING.with(|f| f.borrow_mut().retain(|k| *k != self.0));
        }
    }
    let _done = Done(key);
    let mut result = 0usize;
    // SAFETY: the message and parameters are the ones we received; WM_COPYDATA is marshalled
    // again by the system for the target process. Hung targets return at once.
    let ok = unsafe {
        SendMessageTimeoutW(
            target,
            msg,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG,
            4000,
            Some(&mut result),
        )
    };
    Some(LRESULT(if ok.0 == 0 { 0 } else { result as isize }))
}

/// What a notify-icon message came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Applied {
    /// The answer `Shell_NotifyIcon` gives the app. Apps that change an icon before they add
    /// it, or after the shell was started again, go by it.
    ok: bool,
    /// The icon list changed.
    changed: bool,
    /// There is a message to show.
    balloon: bool,
}

/// Applies a notify-icon message (payload `b`, from the header on).
fn apply_notify_icon(state: &mut State, b: &[u8]) -> Applied {
    const NO: Applied = Applied {
        ok: false,
        changed: false,
        balloon: false,
    };
    let Some(nim) = rd_u32(b, 4) else {
        return NO;
    };
    let n = b.get(HEADER..).unwrap_or(&[]);
    let (Some(hwnd), Some(uid)) = (rd_u32(n, N_HWND), rd_u32(n, N_UID)) else {
        return NO;
    };
    let hwnd = handle(hwnd);
    let flags = rd_u32(n, N_FLAGS).unwrap_or(0);
    let guid = if flags & NIF_GUID != 0 {
        rd_guid(n, N_GUID)
    } else {
        None
    };
    let pos = state.icons.iter().position(|e| e.matches(hwnd, uid, guid));
    match nim {
        NIM_ADD | NIM_MODIFY => {
            let mut changed = pos.is_none();
            let i = match pos {
                Some(i) => i,
                None if nim == NIM_ADD && hwnd != 0 => {
                    state.next_id += 1;
                    state.icons.push(Entry {
                        id: state.next_id,
                        hwnd,
                        uid,
                        guid,
                        callback: 0,
                        version: 0,
                        tip: String::new(),
                        icon: 0,
                        look: 0,
                        hidden: false,
                        pid: 0,
                    });
                    state.icons.len() - 1
                }
                None => return NO,
            };
            let e = &mut state.icons[i];
            // Also of an icon known by its GUID, whose app was started again.
            if nim == NIM_ADD && (e.pid == 0 || e.hwnd != hwnd) && hwnd != 0 {
                (e.hwnd, e.uid) = (hwnd, uid);
                changed = true;
                e.pid = crate::Hwnd::from_raw(HWND(hwnd as *mut _))
                    .process_id()
                    .unwrap_or(0);
            }
            if flags & NIF_MESSAGE != 0 {
                e.callback = rd_u32(n, N_CALLBACK).unwrap_or(0);
            }
            if flags & NIF_ICON != 0 {
                let h = rd_u32(n, N_ICON).map_or(0, handle);
                let copy = if h == 0 {
                    0
                } else {
                    // SAFETY: HICONs are session-wide USER handles; a stale one fails here.
                    unsafe { CopyIcon(HICON(h as *mut _)) }.map_or(0, |c| c.0 as isize)
                };
                e.set_icon(copy);
                changed = true;
            }
            if flags & NIF_TIP != 0 {
                // Some set the same one every second.
                let tip = rd_wstr(n, N_TIP, 128);
                changed |= e.tip != tip;
                e.tip = tip;
            }
            if flags & NIF_STATE != 0 {
                let (st, mask) = (
                    rd_u32(n, N_STATE).unwrap_or(0),
                    rd_u32(n, N_STATE_MASK).unwrap_or(0),
                );
                if mask & NIS_HIDDEN != 0 {
                    let hidden = st & NIS_HIDDEN != 0;
                    changed |= e.hidden != hidden;
                    e.hidden = hidden;
                }
            }
            if guid.is_some() {
                e.guid = guid;
            }
            let mut balloon = false;
            if flags & NIF_INFO != 0 {
                let (id, pid) = (e.id, e.pid);
                let text = rd_wstr(n, N_INFO, 256);
                balloon = !text.is_empty();
                if balloon {
                    state.balloon = Some(Balloon {
                        id,
                        pid,
                        title: rd_wstr(n, N_INFO_TITLE, 64),
                        text,
                    });
                }
            }
            Applied {
                ok: true,
                changed,
                balloon,
            }
        }
        NIM_DELETE => match pos {
            Some(i) => {
                let mut e = state.icons.remove(i);
                e.set_icon(0);
                Applied {
                    ok: true,
                    changed: true,
                    balloon: false,
                }
            }
            None => NO,
        },
        NIM_SETVERSION => {
            if let Some(i) = pos {
                state.icons[i].version = rd_u32(n, N_VERSION).unwrap_or(0);
            }
            Applied {
                ok: pos.is_some(),
                ..NO
            }
        }
        NIM_SETFOCUS => Applied {
            ok: pos.is_some(),
            ..NO
        },
        _ => NO,
    }
}

/// Forgets the icons of apps that ended without removing them (crashed, or were ended).
fn forget_dead(state: &mut State) {
    state.icons.retain_mut(|e| {
        let alive = crate::Hwnd::from_raw(HWND(e.hwnd as *mut _)).is_window();
        if !alive {
            e.set_icon(0);
        }
        alive
    });
}

/// Answers an icon rectangle query (`Shell_NotifyIconGetRect`) for an icon we host.
fn icon_rect(state: &State, b: &[u8]) -> Option<LRESULT> {
    let msg = rd_u32(b, 4)?;
    let hwnd = handle(rd_u32(b, 16)?);
    let uid = rd_u32(b, 20)?;
    let guid = rd_guid(b, 24);
    state.icons.iter().find(|e| e.matches(hwnd, uid, guid))?;
    let r = state.anchor?;
    match msg {
        1 => Some(LRESULT(makelong(r.left, r.top))),
        2 => Some(LRESULT(makelong(r.right, r.bottom))),
        _ => None,
    }
}

unsafe extern "system" fn host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx = CTX.with(|c| {
        c.borrow()
            .as_ref()
            .map(|c| (c.shared.clone(), c.own, c.taskbar_created))
    });
    let Some((shared, own, taskbar_created)) = ctx else {
        // SAFETY: default handling for messages before the context exists.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    if hwnd.0 as isize != own {
        // SAFETY: the TrayNotifyWnd child: default handling.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    match msg {
        // One that says nothing, from a program that made a mistake.
        WM_COPYDATA if lparam.0 == 0 => LRESULT(0),
        WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA the system passes a valid COPYDATASTRUCT and data for the
            // duration of the call.
            let (kind, data) = unsafe {
                let cds = &*(lparam.0 as *const COPYDATASTRUCT);
                let data = if cds.lpData.is_null() || cds.cbData == 0 {
                    &[][..]
                } else {
                    core::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
                };
                (cds.dwData, data)
            };
            match kind {
                COPYDATA_NOTIFY_ICON => {
                    let (done, notify) = {
                        let Ok(mut st) = shared.lock() else {
                            return LRESULT(0);
                        };
                        (apply_notify_icon(&mut st, data), st.notify)
                    };
                    if let Some((win, m)) = notify.filter(|_| done.changed || done.balloon) {
                        win.post(m, if done.balloon { BALLOON } else { 0 }, 0);
                    }
                    // Handled here, not forwarded: Explorer would send it straight back.
                    LRESULT(isize::from(done.ok))
                }
                COPYDATA_ICON_RECT => {
                    let answer = shared.lock().ok().and_then(|st| icon_rect(&st, data));
                    answer.unwrap_or_else(|| forward(msg, wparam, lparam).unwrap_or(LRESULT(0)))
                }
                _ => forward(msg, wparam, lparam).unwrap_or(LRESULT(0)),
            }
        }
        m if m == taskbar_created => {
            // Explorer restarted: make sure apps find us again. Our own broadcast lands here too,
            // when we are already on top, so this does not repeat.
            if ensure_top(own) {
                broadcast_taskbar_created();
            }
            LRESULT(0)
        }
        WM_COMMAND | WM_ACTIVATEAPP => forward(msg, wparam, lparam).unwrap_or(LRESULT(0)),
        m if (WM_USER..0xC000).contains(&m) => forward(msg, wparam, lparam).unwrap_or(LRESULT(0)),
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: default handling (WM_CLOSE destroys the window).
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if let Some(own) = CTX.with(|c| c.borrow().as_ref().map(|c| c.own)) {
        ensure_top(own);
    }
}

impl TrayHost {
    /// Starts the host thread and window. `notify` gets its message posted when icons change.
    pub fn start(notify: Option<(Win, u32)>) -> crate::Result<Self> {
        let shared: Shared = Arc::new(Mutex::new(State {
            notify,
            ..State::default()
        }));
        let (tx, rx) = std::sync::mpsc::channel::<Started>();
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("tray-host".into())
            .spawn(move || run(s, tx))
            .map_err(|_| crate::Error::from_thread())?;
        let (window, marks) = match rx.recv() {
            Ok(Ok(h)) => h,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(_) => {
                let _ = thread.join();
                return Err(crate::Error::from_thread());
            }
        };
        Ok(Self {
            shared,
            window,
            marks,
            thread: Some(thread),
        })
    }

    /// What apps put on their taskbar buttons.
    pub fn marks(&self) -> Option<&Marks> {
        self.marks.as_ref()
    }

    /// Visible icons, in the order they were added.
    pub fn icons(&self) -> Vec<HostedIcon> {
        let Ok(mut st) = self.shared.lock() else {
            return Vec::new();
        };
        forget_dead(&mut st);
        st.icons
            .iter()
            .filter(|e| !e.hidden)
            .map(|e| HostedIcon {
                id: e.id,
                tip: e.tip.clone(),
                pid: e.pid,
                look: e.look,
            })
            .collect()
    }

    /// Calls `f` with the icon's image, if it has one (the lock is held meanwhile).
    pub fn with_icon<R>(&self, id: u64, f: impl FnOnce(&crate::icon::Icon) -> R) -> Option<R> {
        let st = self.shared.lock().ok()?;
        let e = st.icons.iter().find(|e| e.id == id && e.icon != 0)?;
        let icon = crate::icon::Icon::borrowed(HICON(e.icon as *mut _));
        Some(f(&icon))
    }

    /// The dock's band (the host window's rectangle, for apps that read the taskbar's) and its
    /// background-apps button (answered to icon rectangle queries), virtual-screen pixels.
    pub fn set_geometry(&self, band: PxRect, anchor: PxRect) {
        if let Ok(mut st) = self.shared.lock() {
            st.anchor = Some(anchor);
        }
        // SAFETY: our own window; asynchronous so the caller never waits on the host thread.
        let _ = unsafe {
            SetWindowPos(
                HWND(self.window as *mut _),
                None,
                band.left,
                band.top,
                band.right - band.left,
                band.bottom - band.top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
        };
    }

    /// The message an app last asked to show, once.
    pub fn take_balloon(&self) -> Option<Balloon> {
        self.shared.lock().ok()?.balloon.take()
    }

    /// Tells the app that its message was clicked, or that it is gone.
    pub fn balloon_gone(&self, id: u64, clicked: bool) {
        self.tell(id, |_| {
            vec![if clicked {
                NIN_BALLOONUSERCLICK
            } else {
                NIN_BALLOONTIMEOUT
            }]
        });
    }

    /// Sends a click to the icon's app, as Explorer does, at the cursor (or, from the
    /// keyboard, at `at`). The app may then show its menu or window; it is allowed to take
    /// the foreground.
    pub fn click(&self, id: u64, click: Click, at: Option<(i32, i32)>) {
        self.tell_at(id, at, |version| click.events(version));
    }

    /// Sends the icon's app the events `what` gives for its version of the interface.
    fn tell(&self, id: u64, what: impl FnOnce(u32) -> Vec<u32>) {
        self.tell_at(id, None, what);
    }

    fn tell_at(&self, id: u64, at: Option<(i32, i32)>, what: impl FnOnce(u32) -> Vec<u32>) {
        let target = self.shared.lock().ok().and_then(|st| {
            st.icons
                .iter()
                .find(|e| e.id == id)
                .map(|e| (e.hwnd, e.uid, e.callback, e.version, e.pid))
        });
        let Some((hwnd, uid, callback, version, pid)) = target else {
            return;
        };
        if callback == 0 {
            return;
        }
        let mut pt = POINT::default();
        match at {
            Some((x, y)) => pt = POINT { x, y },
            None => {
                // SAFETY: `pt` outlives the call.
                let _ = unsafe { GetCursorPos(&mut pt) };
            }
        }
        // SAFETY: lets the app bring its menu or window to the front; it fails harmlessly if
        // this process may not grant it.
        let _ = unsafe { AllowSetForegroundWindow(pid) };
        for event in what(version) {
            let (w, l) = if version >= 4 {
                (
                    makelong(pt.x, pt.y) as usize,
                    makelong(event as i32, uid as i32),
                )
            } else {
                (uid as usize, event as isize)
            };
            // SAFETY: the app's own callback message with plain integer parameters; does not
            // wait for the app.
            let _ =
                unsafe { SendNotifyMessageW(HWND(hwnd as *mut _), callback, WPARAM(w), LPARAM(l)) };
        }
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        // SAFETY: asks the host window to close; its thread then ends its loop.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.window as *mut _)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What the thread says once its windows are there: the host's, and the marks.
type Started = crate::Result<(isize, Option<Marks>)>;

fn run(shared: Shared, tx: std::sync::mpsc::Sender<Started>) {
    // SAFETY: a null module name returns this executable's handle.
    let hinstance = match unsafe { GetModuleHandleW(PCWSTR::null()) } {
        Ok(h) => h,
        Err(e) => {
            let _ = tx.send(Err(e));
            return;
        }
    };
    for (class, proc_) in [
        (w!("Shell_TrayWnd"), Some(host_wndproc as _)),
        (w!("TrayNotifyWnd"), Some(host_wndproc as _)),
    ] {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc_,
            hInstance: hinstance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // SAFETY: the class structure is complete; registering twice (a second host in this
        // process) fails harmlessly and the existing class is used.
        unsafe { RegisterClassExW(&wc) };
    }
    // SAFETY: a hidden tool window of our class; never shown.
    let own = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("Shell_TrayWnd"),
            PCWSTR::null(),
            WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            let _ = tx.send(Err(e));
            return;
        }
    };
    // Some apps look for the notification area child to read its rectangle.
    // SAFETY: a child of our window, destroyed with it.
    let _ = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("TrayNotifyWnd"),
            PCWSTR::null(),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(own),
            None,
            Some(hinstance.into()),
            None,
        )
    };
    // SAFETY: a static name.
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    CTX.with(|c| {
        *c.borrow_mut() = Some(ThreadCtx {
            shared: shared.clone(),
            own: own.0 as isize,
            taskbar_created,
        })
    });
    ensure_top(own.0 as isize);
    HOST.store(own.0 as isize, core::sync::atomic::Ordering::SeqCst);
    // SAFETY: out-of-context hook delivered to this thread's message loop; unhooked below.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    let notify = shared.lock().ok().and_then(|st| st.notify);
    let marks = Marks::start(own, notify)
        .inspect_err(|e| eprintln!("no progress on the dock's icons: {e}"))
        .ok();
    let _ = tx.send(Ok((own.0 as isize, marks)));
    // Running apps add their icons again; this time they reach us.
    broadcast_taskbar_created();
    let mut m = MSG::default();
    // SAFETY: a standard message loop for this thread's windows.
    unsafe {
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
    }
    HOST.store(0, core::sync::atomic::Ordering::SeqCst);
    CTX.with(|c| *c.borrow_mut() = None);
    if let Ok(mut st) = shared.lock() {
        for e in st.icons.iter_mut() {
            e.set_icon(0);
        }
        st.icons.clear();
    }
    // Explorer is again the window apps find: apps that handle TaskbarCreated add their icons
    // there.
    broadcast_taskbar_created();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(nim: u32, hwnd: u32, uid: u32, flags: u32, tip: &str) -> Vec<u8> {
        let mut b = vec![0u8; HEADER + 956];
        b[0..4].copy_from_slice(&0x3475_3423u32.to_le_bytes());
        b[4..8].copy_from_slice(&nim.to_le_bytes());
        let n = HEADER;
        b[n..n + 4].copy_from_slice(&956u32.to_le_bytes());
        b[n + N_HWND..n + N_HWND + 4].copy_from_slice(&hwnd.to_le_bytes());
        b[n + N_UID..n + N_UID + 4].copy_from_slice(&uid.to_le_bytes());
        b[n + N_FLAGS..n + N_FLAGS + 4].copy_from_slice(&flags.to_le_bytes());
        b[n + N_CALLBACK..n + N_CALLBACK + 4].copy_from_slice(&0x8001u32.to_le_bytes());
        for (i, u) in tip.encode_utf16().enumerate() {
            let at = n + N_TIP + i * 2;
            b[at..at + 2].copy_from_slice(&u.to_le_bytes());
        }
        b
    }

    #[test]
    fn applies_add_modify_hide_and_delete() {
        let mut st = State::default();
        let apply = |b: &[u8], st: &mut State| apply_notify_icon(st, b);
        assert!(
            apply(
                &payload(NIM_ADD, 0x1234, 7, NIF_MESSAGE | NIF_TIP, "Steam"),
                &mut st
            )
            .ok
        );
        assert_eq!(st.icons.len(), 1);
        assert_eq!(st.icons[0].tip, "Steam");
        assert_eq!(st.icons[0].callback, 0x8001);
        assert!(
            apply(
                &payload(NIM_MODIFY, 0x1234, 7, NIF_TIP, "Steam - online"),
                &mut st
            )
            .ok
        );
        assert_eq!(st.icons[0].tip, "Steam - online");
        // Once more: there is nothing new to show.
        let again = payload(NIM_MODIFY, 0x1234, 7, NIF_TIP, "Steam - online");
        let again = apply(&again, &mut st);
        assert!(again.ok && !again.changed);
        let other = payload(NIM_MODIFY, 0x1234, 7, NIF_TIP, "Steam - away");
        assert!(apply(&other, &mut st).changed);
        let mut hide = payload(NIM_MODIFY, 0x1234, 7, NIF_STATE, "");
        hide[HEADER + N_STATE..HEADER + N_STATE + 4].copy_from_slice(&1u32.to_le_bytes());
        hide[HEADER + N_STATE_MASK..HEADER + N_STATE_MASK + 4].copy_from_slice(&1u32.to_le_bytes());
        apply_notify_icon(&mut st, &hide);
        assert!(st.icons[0].hidden);
        // An unknown icon is not created by MODIFY.
        assert!(!apply(&payload(NIM_MODIFY, 0x9999, 1, NIF_TIP, "x"), &mut st).ok);
        assert!(apply(&payload(NIM_DELETE, 0x1234, 7, 0, ""), &mut st).ok);
        assert!(st.icons.is_empty());
        // It is gone: the app hears it, and adds it again.
        assert!(!apply(&payload(NIM_DELETE, 0x1234, 7, 0, ""), &mut st).ok);
        assert!(!apply(&payload(NIM_MODIFY, 0x1234, 7, NIF_TIP, "x"), &mut st).ok);
        assert!(!apply(&payload(NIM_SETVERSION, 0x1234, 7, 0, ""), &mut st).ok);
    }

    #[test]
    fn icons_of_ended_apps_go_and_an_app_started_again_keeps_its_one() {
        let mut st = State::default();
        let mut add = payload(NIM_ADD, 0x7FFF_FFF0, 7, NIF_MESSAGE | NIF_GUID, "");
        add[HEADER + N_GUID] = 9;
        apply_notify_icon(&mut st, &add);
        // The same GUID from a new window.
        add[HEADER + N_HWND..HEADER + N_HWND + 4].copy_from_slice(&0x7FFF_FFE0u32.to_le_bytes());
        assert!(apply_notify_icon(&mut st, &add).ok);
        assert_eq!(st.icons.len(), 1);
        assert_eq!(st.icons[0].hwnd, 0x7FFF_FFE0);
        // Neither is a window.
        forget_dead(&mut st);
        assert!(st.icons.is_empty());
    }

    #[test]
    fn balloons_are_read() {
        let mut st = State::default();
        let put = |b: &mut [u8], at: usize, t: &str| {
            for (i, u) in t.encode_utf16().enumerate() {
                let at = HEADER + at + i * 2;
                b[at..at + 2].copy_from_slice(&u.to_le_bytes());
            }
        };
        let mut b = payload(NIM_MODIFY, 0x1234, 7, NIF_INFO, "");
        put(&mut b, N_INFO, "ubuntu.iso has finished downloading.");
        put(&mut b, N_INFO_TITLE, "Download completed");
        // Nothing to show it at.
        assert_eq!(apply_notify_icon(&mut st, &b), Applied::default());
        apply_notify_icon(&mut st, &payload(NIM_ADD, 0x1234, 7, NIF_MESSAGE, ""));
        assert!(apply_notify_icon(&mut st, &b).balloon);
        let got = st.balloon.take().unwrap();
        assert_eq!(got.id, st.icons[0].id);
        assert_eq!(got.title, "Download completed");
        assert_eq!(got.text, "ubuntu.iso has finished downloading.");
        // No text: the app takes its message away.
        let gone = payload(NIM_MODIFY, 0x1234, 7, NIF_INFO, "");
        assert!(!apply_notify_icon(&mut st, &gone).balloon);
        assert!(st.balloon.is_none());
    }

    #[test]
    fn short_payloads_are_ignored() {
        let mut st = State::default();
        assert_eq!(apply_notify_icon(&mut st, &[0u8; 6]), Applied::default());
        assert_eq!(apply_notify_icon(&mut st, &[0u8; 12]), Applied::default());
        assert!(st.icons.is_empty());
    }

    /// Adds and removes an icon through the real `Shell_NotifyIconW` while the host runs.
    /// Ignored: it briefly routes the session's tray messages through this test process (and
    /// Explorer's hidden tray gets the test icon too, then loses it).
    #[test]
    #[ignore = "routes the session's tray through the test for a moment"]
    fn receives_icons_from_shell_notify_icon() {
        use windows::Win32::UI::Shell::{
            NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
        };
        let host = TrayHost::start(None).unwrap();
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(host.window as *mut _),
            uID: 42,
            uFlags: NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: 0x8009,
            ..Default::default()
        };
        for (i, u) in "crowshell test icon".encode_utf16().enumerate() {
            nid.szTip[i] = u;
        }
        // SAFETY: a complete NOTIFYICONDATAW for a window of this process.
        assert!(unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool());
        let icons = host.icons();
        let found = icons.iter().find(|i| i.tip == "crowshell test icon");
        assert!(found.is_some(), "{icons:?}");
        assert_eq!(found.unwrap().pid, std::process::id());
        // SAFETY: as above.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
        assert!(!host.icons().iter().any(|i| i.tip == "crowshell test icon"));
        drop(host);
    }

    #[test]
    fn apps_hear_of_clicks_in_the_words_of_their_version() {
        assert_eq!(Click::Left.events(0), [0x201, 0x202]);
        assert_eq!(Click::Left.events(4), [0x201, 0x202, NIN_SELECT]);
        assert_eq!(Click::Double.events(0), [0x203, 0x202]);
        assert_eq!(Click::Right.events(4), [0x204, 0x205, 0x7B]);
        assert_eq!(Click::Enter.events(4), [NIN_KEYSELECT]);
        assert_eq!(Click::Menu.events(0), [0x204, 0x205]);
    }

    #[test]
    fn packs_coordinates_like_makelparam() {
        assert_eq!(makelong(10, 20), 10 | (20 << 16));
        assert_eq!(makelong(-1, 5) & 0xFFFF, 0xFFFF);
    }
}
