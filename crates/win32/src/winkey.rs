//! The Windows key opens CrowShell's launcher instead of Windows' Start (Lucent's approach,
//! `src-tauri/src/win32/win_key.rs`).
//!
//! A `WH_KEYBOARD_LL` hook on its own thread holds a Windows key press back until it is clear
//! what it is for. Released alone: Windows never saw it, so Start cannot open, and the dock is
//! told to open its launcher (also Win+S and Win+R). Win+E, Win+I, Win+A, Win+N, Win+X, Win+U and Win+Pause
//! open CrowShell's Files, Settings, quick settings, calendar and power menu, and Ctrl+Shift+Esc opens Tasks ([`Action`]). Any other key
//! first (Win+R, Win+Shift+S...): the held press is replayed just before that key, so every
//! other shortcut still works. Alt+Tab opens CrowShell's window switcher: Tab and Shift+Tab
//! (or the arrows) move while Alt is held, Esc cancels, releasing Alt switches. The volume and
//! media keys are applied by the dock, which shows its own pop-up instead of Windows'. The hook steps aside (the key
//! goes to Windows as usual) when it is off, when a fullscreen app is in front (games), when
//! Ctrl or Alt is already down, and when the foreground window is elevated (UIPI would
//! drop the replayed keys there). Safety fallback: while the dock is not responding
//! (`IsHungAppWindow`) the key goes to Windows, so a frozen dock never takes Start away.
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-ishungappwindow>
//!
//! - <https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelkeyboardproc>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowshookexw>
//! - <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput>
//!
//! No DLL is injected: a low-level hook runs in this process. The hook procedure only reads
//! state and posts messages; replaying keys and telling the dock happen on short worker threads,
//! so Windows never waits on it (a slow low-level hook is skipped and then removed).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_FOREGROUND,
    GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG, PM_NOREMOVE, PeekMessageW,
    PostMessageW, PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WINEVENT_OUTOFCONTEXT, WM_APP, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_USER,
};

use crate::Win;

pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
const VK_L: u32 = 0x4C;

/// What the dock is asked to do (`wparam` of its notification).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Win alone: open (or close) the launcher.
    Launcher,
    /// Win+E.
    Files,
    /// Win+I.
    Settings,
    /// Ctrl+Shift+Esc.
    Tasks,
    /// Win+A.
    QuickSettings,
    /// Win+N.
    Calendar,
    /// Alt+Tab pressed: open the switcher on the next window.
    SwitchOpenNext,
    /// Alt+Shift+Tab pressed: open the switcher on the previous window.
    SwitchOpenPrev,
    /// Tab again (or Right) while Alt is held.
    SwitchNext,
    /// Shift+Tab again (or Left) while Alt is held.
    SwitchPrev,
    /// Alt released: switch to the selected window.
    SwitchCommit,
    /// Esc while Alt is held: close the switcher.
    SwitchCancel,
    /// Volume keys and media keys (the dock shows its own pop-up instead of Windows').
    VolumeUp,
    VolumeDown,
    VolumeMute,
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
    MediaStop,
    /// Win+X: the power menu.
    PowerMenu,
    /// Win+V: clipboard history.
    Clipboard,
    /// Win+Tab: the overview of open windows.
    TaskView,
    /// Win+Shift+S or Print Screen: the screenshot tool.
    Screenshot,
    /// Win+. or Win+;: the emoji picker.
    Emoji,
    /// Win+D: show the desktop (minimize every window), or bring them back.
    ShowDesktop,
    /// Win+M: minimize every window.
    MinimizeAll,
    /// Win+1 ... Win+9, Win+0: the dock's app at this position (0-based), as a click on it.
    DockApp(u8),
    /// Win+Left, Win+Right, Win+Up, Win+Down: snap the window in front (only taken while
    /// [`set_snap`] is on, that is without Explorer).
    SnapLeft,
    SnapRight,
    SnapUp,
    SnapDown,
    /// Win+Shift+Left, Win+Shift+Right: the window in front to the next display (taken with
    /// the snap keys).
    MoveLeft,
    MoveRight,
    /// Win+Home: minimize every window but the one in front (taken with the snap keys).
    OnlyThis,
    /// Win+Shift+Tab: Flip 3D.
    Flip,
    /// Win+R: the Run window.
    Run,
    /// Win+F: files to look for, as in Windows 7 (Windows 11's Feedback Hub needs Explorer).
    FindFiles,
    /// Win+Q, Win+S: search.
    Search,
    /// Ctrl+Alt and the wheel over a title bar (`lparam` is the window; taken while
    /// [`set_extras`] is on): more of the window shows, or less.
    FadeIn,
    FadeOut,
    /// Win+U: Accessibility settings.
    Accessibility,
    /// Win+Pause: this PC's details.
    About,
    /// Win+Plus, Win+Minus: the Magnifier, larger or smaller; Win+Esc: off (taken while it
    /// runs).
    MagnifyIn,
    MagnifyOut,
    MagnifyOff,
    /// Win+Shift+C: the color picker (unless [`set_color_picker`] is off).
    ColorPicker,
    /// Win+P: how to use the displays. (This and the next ones are taken without Explorer.)
    Project,
    /// Win+K: wireless displays.
    Cast,
    /// Win+B: the keyboard goes to the background apps on the dock.
    Tray,
    /// Win+T, Win+Shift+T: the keyboard goes along the dock's apps.
    NextTile,
    PreviousTile,
    /// Win+,: the desktop shows until the Windows key is let go.
    Peek,
    PeekEnd,
    /// Win+Shift+M: what Win+M minimized comes back.
    RestoreAll,
    /// Win+Shift+Up, Win+Shift+Down: the window in front is as tall as the screen, or not.
    Taller,
    LessTall,
    /// Win+G: the PC's numbers.
    Numbers,
    /// Win+W: the gadgets come to the front.
    Gadgets,
    /// Win+C and the Copilot key: the PC helper, in the place of Windows'.
    Helper,
    /// Ctrl+Alt+Tab: the switcher stays until a window is chosen.
    SwitchStay,
    /// The keyboard's language may have been changed (told while [`set_languages`] is on).
    Language,
    /// Win+Shift+1 ... 9, 0: another window of the dock's app at this position.
    NewWindow(u8),
    /// Caps Lock or Num Lock was pressed (told while [`set_lock_keys`] is on; the key goes on
    /// to Windows).
    LockKey,
    /// Win and the key left of 1 (taken while [`set_terminal`] is on): the terminal that
    /// slides down.
    Terminal,
    /// Win+L: lock. Not left to Windows: pressing it for the user (the replay) may not count.
    Lock,
    /// The words in a part of the screen, a film of it.
    ReadText,
    Film,
    /// A film of the display, right away; or the end of the one that is being made.
    FilmNow,
    /// Win+Print Screen: a picture of all displays, right away.
    ScreenNow,
    /// A keyboard's key for the browser (taken without Explorer, unless one is in front).
    Browser,
    /// Up or Down while Alt is held: the row above or below.
    SwitchUp,
    SwitchDown,
    /// Delete while Alt is held: close the selected window.
    SwitchClose,
}

impl Action {
    pub fn from_wparam(w: usize) -> Option<Self> {
        Some(match w {
            0 => Action::Launcher,
            1 => Action::Files,
            2 => Action::Settings,
            3 => Action::Tasks,
            4 => Action::QuickSettings,
            5 => Action::Calendar,
            6 => Action::SwitchOpenNext,
            7 => Action::SwitchOpenPrev,
            8 => Action::SwitchNext,
            9 => Action::SwitchPrev,
            10 => Action::SwitchCommit,
            11 => Action::SwitchCancel,
            12 => Action::VolumeUp,
            13 => Action::VolumeDown,
            14 => Action::VolumeMute,
            15 => Action::MediaPlayPause,
            16 => Action::MediaNext,
            17 => Action::MediaPrevious,
            18 => Action::PowerMenu,
            19 => Action::Clipboard,
            20 => Action::TaskView,
            21 => Action::Screenshot,
            22 => Action::Emoji,
            23 => Action::ShowDesktop,
            24 => Action::MinimizeAll,
            25 => Action::SnapLeft,
            26 => Action::SnapRight,
            27 => Action::SnapUp,
            28 => Action::SnapDown,
            29 => Action::MoveLeft,
            30 => Action::MoveRight,
            31 => Action::OnlyThis,
            32 => Action::Accessibility,
            33 => Action::About,
            34 => Action::Lock,
            35 => Action::Flip,
            36 => Action::Run,
            37 => Action::Search,
            38 => Action::FadeIn,
            39 => Action::FadeOut,
            40 => Action::MagnifyIn,
            41 => Action::MagnifyOut,
            42 => Action::MagnifyOff,
            50 => Action::ColorPicker,
            60 => Action::Project,
            61 => Action::Cast,
            62 => Action::Tray,
            63 => Action::NextTile,
            64 => Action::PreviousTile,
            65 => Action::Peek,
            66 => Action::PeekEnd,
            67 => Action::RestoreAll,
            68 => Action::Taller,
            69 => Action::LessTall,
            70 => Action::Numbers,
            71 => Action::Gadgets,
            74 => Action::Helper,
            72 => Action::SwitchStay,
            73 => Action::Language,
            46 => Action::LockKey,
            43 => Action::ReadText,
            44 => Action::Film,
            45 => Action::FilmNow,
            47 => Action::Terminal,
            80 => Action::ScreenNow,
            81 => Action::MediaStop,
            82 => Action::Browser,
            83 => Action::SwitchUp,
            84 => Action::SwitchDown,
            85 => Action::SwitchClose,
            86 => Action::FindFiles,
            100..=109 => Action::DockApp((w - 100) as u8),
            120..=129 => Action::NewWindow((w - 120) as u8),
            _ => return None,
        })
    }

    /// The `wparam` the dock receives for this action (the inverse of `from_wparam`).
    pub fn to_wparam(self) -> usize {
        match self {
            Action::Launcher => 0,
            Action::Files => 1,
            Action::Settings => 2,
            Action::Tasks => 3,
            Action::QuickSettings => 4,
            Action::Calendar => 5,
            Action::SwitchOpenNext => 6,
            Action::SwitchOpenPrev => 7,
            Action::SwitchNext => 8,
            Action::SwitchPrev => 9,
            Action::SwitchCommit => 10,
            Action::SwitchCancel => 11,
            Action::VolumeUp => 12,
            Action::VolumeDown => 13,
            Action::VolumeMute => 14,
            Action::MediaPlayPause => 15,
            Action::MediaNext => 16,
            Action::MediaPrevious => 17,
            Action::PowerMenu => 18,
            Action::Clipboard => 19,
            Action::TaskView => 20,
            Action::Screenshot => 21,
            Action::Emoji => 22,
            Action::ShowDesktop => 23,
            Action::MinimizeAll => 24,
            Action::SnapLeft => 25,
            Action::SnapRight => 26,
            Action::SnapUp => 27,
            Action::SnapDown => 28,
            Action::MoveLeft => 29,
            Action::MoveRight => 30,
            Action::OnlyThis => 31,
            Action::Accessibility => 32,
            Action::About => 33,
            Action::Lock => 34,
            Action::Flip => 35,
            Action::Run => 36,
            Action::Search => 37,
            Action::FadeIn => 38,
            Action::FadeOut => 39,
            Action::MagnifyIn => 40,
            Action::MagnifyOut => 41,
            Action::MagnifyOff => 42,
            Action::ColorPicker => 50,
            Action::Project => 60,
            Action::Cast => 61,
            Action::Tray => 62,
            Action::NextTile => 63,
            Action::PreviousTile => 64,
            Action::Peek => 65,
            Action::PeekEnd => 66,
            Action::RestoreAll => 67,
            Action::Taller => 68,
            Action::LessTall => 69,
            Action::Numbers => 70,
            Action::Gadgets => 71,
            Action::Helper => 74,
            Action::SwitchStay => 72,
            Action::Language => 73,
            Action::LockKey => 46,
            Action::ReadText => 43,
            Action::Film => 44,
            Action::FilmNow => 45,
            Action::Terminal => 47,
            Action::ScreenNow => 80,
            Action::MediaStop => 81,
            Action::Browser => 82,
            Action::SwitchUp => 83,
            Action::SwitchDown => 84,
            Action::SwitchClose => 85,
            Action::FindFiles => 86,
            Action::DockApp(i) => 100 + (i as usize).min(9),
            Action::NewWindow(i) => 120 + (i as usize).min(9),
        }
    }

    /// The volume and media keys CrowShell handles (VK_VOLUME_*, VK_MEDIA_*).
    pub fn for_media_key(vk: u32) -> Option<Self> {
        match vk {
            0xAF => Some(Action::VolumeUp),
            0xAE => Some(Action::VolumeDown),
            0xAD => Some(Action::VolumeMute),
            0xB3 => Some(Action::MediaPlayPause),
            0xB0 => Some(Action::MediaNext),
            0xB1 => Some(Action::MediaPrevious),
            0xB2 => Some(Action::MediaStop),
            _ => None,
        }
    }

    /// The keys some keyboards have for a browser (VK_BROWSER_SEARCH, _FAVORITES, _HOME).
    pub fn for_browser_key(vk: u32) -> Option<Self> {
        match vk {
            0xAA => Some(Action::Search),
            0xAB | 0xAC => Some(Action::Browser),
            _ => None,
        }
    }

    /// What Win and a key (with Shift) is for, where the hook doesn't hear of it.
    pub fn for_shortcut(vk: u32, shift: bool) -> Option<Self> {
        match shift {
            true => Self::for_shift_key(vk),
            false => Self::for_key(vk),
        }
    }

    /// The Win+Shift+<key> shortcuts CrowShell takes over.
    fn for_shift_key(vk: u32) -> Option<Self> {
        match vk {
            0x53 => Some(Action::Screenshot), // S
            0x54 => Some(Action::ReadText),   // T
            0x52 => Some(Action::Film),       // R
            0x09 => Some(Action::Flip),       // Tab
            0x86 => Some(Action::Helper),     // F23: the Copilot key
            0x43 if COLORS.load(Ordering::SeqCst) => Some(Action::ColorPicker), // C
            0x25 if SNAP.load(Ordering::SeqCst) => Some(Action::MoveLeft),
            0x27 if SNAP.load(Ordering::SeqCst) => Some(Action::MoveRight),
            _ if !SNAP.load(Ordering::SeqCst) => None, // Explorer's
            0x26 => Some(Action::Taller),
            0x28 => Some(Action::LessTall),
            0x4D => Some(Action::RestoreAll), // M
            0x56 => Some(Action::Calendar),   // V: the notifications
            0x31..=0x39 => Some(Action::NewWindow((vk - 0x31) as u8)),
            0x30 => Some(Action::NewWindow(9)),
            _ => None,
        }
    }

    /// The Win+<key> shortcuts CrowShell takes over.
    fn for_key(vk: u32) -> Option<Self> {
        match vk {
            0x45 => Some(Action::Files),         // E
            0x49 => Some(Action::Settings),      // I
            0x41 => Some(Action::QuickSettings), // A
            0x4E => Some(Action::Calendar),      // N
            0x58 => Some(Action::PowerMenu),     // X
            0x56 => Some(Action::Clipboard),     // V
            0x09 => Some(Action::TaskView),      // Tab
            0xBE | 0xBA => Some(Action::Emoji),  // . and ;
            0x51 | 0x53 => Some(Action::Search), // Q and S
            0x52 => Some(Action::Run),           // R
            VK_L => Some(Action::Lock),
            0x44 => Some(Action::ShowDesktop), // D
            0x4D => Some(Action::MinimizeAll), // M
            0x31..=0x39 => Some(Action::DockApp((vk - 0x31) as u8)), // 1 ... 9
            0x30 => Some(Action::DockApp(9)),  // 0
            0x55 => Some(Action::Accessibility), // U
            0x13 => Some(Action::About),       // Pause
            vk if vk == TERMINAL.load(Ordering::SeqCst) => Some(Action::Terminal),
            0xBB | 0x6B => Some(Action::MagnifyIn),  // +
            0xBD | 0x6D => Some(Action::MagnifyOut), // -
            VK_ESC if crate::magnify::running() => Some(Action::MagnifyOff),
            0x24 if SNAP.load(Ordering::SeqCst) => Some(Action::OnlyThis), // Home
            0x25..=0x28 if SNAP.load(Ordering::SeqCst) => Some(match vk {
                0x25 => Action::SnapLeft,
                0x26 => Action::SnapUp,
                0x27 => Action::SnapRight,
                _ => Action::SnapDown,
            }),
            _ if !SNAP.load(Ordering::SeqCst) => None, // Explorer's
            0x50 => Some(Action::Project),
            0x4B => Some(Action::Cast),      // K
            0x42 => Some(Action::Tray),      // B
            0x54 => Some(Action::NextTile),  // T
            0xBC => Some(Action::Peek),      // ,
            0x47 => Some(Action::Numbers),   // G
            0x57 => Some(Action::Gadgets),   // W
            0x43 => Some(Action::Helper),    // C
            0x46 => Some(Action::FindFiles), // F
            _ => None,
        }
    }
}

/// What the hook does with one key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// Held back or consumed: Windows does not see it.
    Swallow,
    /// Another key while Win is held back: replay the Win press, then this key.
    ReplayWinThen,
    /// Another key while Win and Shift are held back (Win+Shift+Left): replay Win, then
    /// Shift (the vk given), then this key.
    ReplayWinShiftThen(u32),
    /// Swallowed; the dock does this.
    Do(Action),
}

/// The Windows key detector (pure; unit tested). `take_over` is read only when Win goes down.
#[derive(Debug, Default)]
pub struct LoneWin {
    down: Option<u32>,
    /// The Win press has not reached Windows (not replayed).
    held_back: bool,
    /// A shortcut used the held-back press: its release is swallowed too, no launcher.
    consumed: bool,
    /// A key whose press was taken: its release is swallowed.
    swallow_up: Option<u32>,
    /// Shift pressed while Win is held back (perhaps Win+Shift+S): held back too.
    shift: Option<u32>,
    /// Shift was down before Win, so Windows knows (set by the caller).
    shift_before: bool,
}

fn is_shift(vk: u32) -> bool {
    matches!(vk, 0x10 | 0xA0 | 0xA1)
}

impl LoneWin {
    pub const fn new() -> Self {
        Self {
            down: None,
            held_back: false,
            consumed: false,
            swallow_up: None,
            shift: None,
            shift_before: false,
        }
    }

    pub fn key(&mut self, vk: u32, pressed: bool, take_over: bool) -> Verdict {
        if !pressed && self.swallow_up == Some(vk) {
            self.swallow_up = None;
            return Verdict::Swallow;
        }
        // The release of a Shift that Windows never saw.
        if !pressed && self.shift == Some(vk) {
            self.shift = None;
            return Verdict::Swallow;
        }
        let is_win = vk == VK_LWIN || vk == VK_RWIN;
        match (self.down, is_win, pressed) {
            (None, true, true) => {
                self.down = Some(vk);
                self.held_back = take_over;
                self.consumed = false;
                if take_over {
                    Verdict::Swallow
                } else {
                    Verdict::Pass
                }
            }
            // Auto-repeat of the held Win key.
            (Some(held), true, true) if held == vk => {
                if self.held_back {
                    Verdict::Swallow
                } else {
                    Verdict::Pass
                }
            }
            (Some(held), true, false) if held == vk => {
                let (held_back, consumed) = (self.held_back, self.consumed);
                self.down = None;
                self.held_back = false;
                self.consumed = false;
                match (held_back, consumed) {
                    (true, false) => Verdict::Do(Action::Launcher),
                    (true, true) => Verdict::Swallow, // Windows never saw the press
                    _ => Verdict::Pass,
                }
            }
            // Shift while Win is held back: wait for the next key (Win+Shift+S).
            (Some(_), false, true) if self.held_back && is_shift(vk) => {
                self.shift = Some(vk);
                self.consumed = true;
                Verdict::Swallow
            }
            // Win+Shift+S and the like: CrowShell's.
            (Some(_), false, true)
                if self.held_back
                    && (self.shift.is_some() || self.shift_before)
                    && Action::for_shift_key(vk).is_some() =>
            {
                self.consumed = true;
                self.swallow_up = Some(vk);
                Verdict::Do(Action::for_shift_key(vk).unwrap_or(Action::Launcher))
            }
            // Win+Shift+<another key>: Windows' (move a window to the other monitor ...).
            (Some(_), _, true) if self.held_back && self.shift.is_some() => {
                let shift = self.shift.take().unwrap_or(0xA0);
                self.held_back = false;
                self.consumed = false;
                Verdict::ReplayWinShiftThen(shift)
            }
            // Win+L locks: the keys are let go on the lock screen, where no hook hears it.
            // Forget them, or the first Win press after unlocking would do nothing.
            (Some(_), false, true) if vk == VK_L && !self.shift_before => {
                let held_back = self.held_back;
                *self = Self::new();
                if held_back {
                    Verdict::Do(Action::Lock)
                } else {
                    Verdict::Pass
                }
            }
            // Win+E, Win+I, Win+A, Win+N: CrowShell's.
            (Some(_), false, true)
                if self.held_back && !self.shift_before && Action::for_key(vk).is_some() =>
            {
                self.consumed = true;
                self.swallow_up = Some(vk);
                Verdict::Do(Action::for_key(vk).unwrap_or(Action::Launcher))
            }
            // Any other key (or the other Win key) pressed while Win is held: Windows' shortcut.
            (Some(_), _, true) if self.held_back => {
                self.held_back = false;
                self.consumed = false;
                Verdict::ReplayWinThen
            }
            _ => Verdict::Pass,
        }
    }

    /// Ctrl+Shift+Esc (checked by the caller): taken, and its release swallowed.
    pub fn take_chord(&mut self, vk: u32) -> Verdict {
        self.swallow_up = Some(vk);
        Verdict::Do(Action::Tasks)
    }

    /// The keys may be let go where no hook hears it ([`SwitchedAway`]): they are not held any
    /// more, or every key would be taken for a shortcut until Win is pressed again.
    pub fn forget(&mut self) {
        *self = Self::new();
    }

    /// A key the caller took while Win is held (Win+Print Screen): no launcher when Win is let
    /// go.
    pub fn used(&mut self) {
        if self.down.is_some() {
            self.consumed = true;
        }
    }

    /// Win+Alt+R (checked by the caller): taken, and no launcher when Win is let go.
    pub fn take_film(&mut self, vk: u32) -> Verdict {
        self.swallow_up = Some(vk);
        self.consumed = true;
        Verdict::Do(Action::FilmNow)
    }
}

const VK_TAB: u32 = 0x09;
const VK_ESC: u32 = 0x1B;
const VK_LEFT: u32 = 0x25;
const VK_UP: u32 = 0x26;
const VK_RIGHT: u32 = 0x27;
const VK_DOWN: u32 = 0x28;
const VK_DEL: u32 = 0x2E;
const VK_ALT: u32 = 0x12;
const VK_LALT: u32 = 0xA4;
const VK_RALT: u32 = 0xA5;

/// What the hook does with a key for the window switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchVerdict {
    /// Not the switcher's: pass on to the Windows key logic.
    NotMine,
    Swallow,
    Do(Action),
    /// Alt released: swallowed; the release is replayed after a masking key (so the app behind
    /// does not open its menu bar), then the switch happens.
    Commit,
}

/// The Alt+Tab detector (pure; unit tested). `take_over` is read when a session starts.
#[derive(Debug, Default)]
pub struct AltTab {
    active: bool,
    swallow_up: Option<u32>,
}

impl AltTab {
    pub const fn new() -> Self {
        Self {
            active: false,
            swallow_up: None,
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    /// As [`LoneWin::forget`]: until Alt is let go, every other key is taken. Whether the
    /// switcher was open.
    pub fn forget(&mut self) -> bool {
        core::mem::take(self).active
    }

    pub fn key(
        &mut self,
        vk: u32,
        pressed: bool,
        alt_down: bool,
        shift: bool,
        take_over: bool,
    ) -> SwitchVerdict {
        if !pressed && self.swallow_up == Some(vk) {
            self.swallow_up = None;
            return SwitchVerdict::Swallow;
        }
        let is_alt = matches!(vk, VK_ALT | VK_LALT | VK_RALT);
        if !self.active {
            if pressed && vk == VK_TAB && alt_down && take_over {
                self.active = true;
                self.swallow_up = Some(vk);
                return SwitchVerdict::Do(if shift {
                    Action::SwitchOpenPrev
                } else {
                    Action::SwitchOpenNext
                });
            }
            return SwitchVerdict::NotMine;
        }
        match (vk, pressed) {
            (_, false) if is_alt => {
                self.active = false;
                SwitchVerdict::Commit
            }
            (VK_TAB, true) => {
                self.swallow_up = Some(vk);
                SwitchVerdict::Do(if shift {
                    Action::SwitchPrev
                } else {
                    Action::SwitchNext
                })
            }
            (VK_RIGHT, true) => {
                self.swallow_up = Some(vk);
                SwitchVerdict::Do(Action::SwitchNext)
            }
            (VK_LEFT, true) => {
                self.swallow_up = Some(vk);
                SwitchVerdict::Do(Action::SwitchPrev)
            }
            (VK_UP | VK_DOWN | VK_DEL, true) => {
                self.swallow_up = Some(vk);
                SwitchVerdict::Do(match vk {
                    VK_UP => Action::SwitchUp,
                    VK_DOWN => Action::SwitchDown,
                    _ => Action::SwitchClose,
                })
            }
            (VK_ESC, true) => {
                // Alt is still held: its release later passes on normally.
                self.active = false;
                self.swallow_up = Some(vk);
                SwitchVerdict::Do(Action::SwitchCancel)
            }
            // Alt auto-repeat and Shift pass; other keys while switching are swallowed.
            (_, true) if is_alt || matches!(vk, 0x10 | 0xA0 | 0xA1) => SwitchVerdict::NotMine,
            _ => SwitchVerdict::Swallow,
        }
    }
}

/// `dwExtraInfo` of our own replayed events, so the hook lets them through.
const OWN_INPUT: usize = 0x4352_4F57; // "CROW"
/// An unassigned key tapped before the dock takes the foreground: Windows lets the process that
/// sent the last input bring a window forward.
const VK_MASK: u16 = 0xE8;
const MSG_OPEN: u32 = WM_APP + 1;
const MSG_REPLAY: u32 = WM_APP + 2;

static STATE: Mutex<LoneWin> = Mutex::new(LoneWin::new());
static SWITCH: Mutex<AltTab> = Mutex::new(AltTab::new());
const MSG_COMMIT: u32 = WM_APP + 4;
/// Tell the dock without the masking key (it takes no foreground).
const MSG_NOTIFY: u32 = WM_APP + 5;
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static ENABLED: AtomicBool = AtomicBool::new(true);
static FULLSCREEN: AtomicBool = AtomicBool::new(false);
/// Win+arrows are CrowShell's (no Explorer to snap windows).
static SNAP: AtomicBool = AtomicBool::new(false);

/// Ctrl+Alt and the wheel over a title bar are CrowShell's.
static EXTRAS: AtomicBool = AtomicBool::new(false);
/// A mouse hook is installed (only while Ctrl and Alt are held).
static MOUSE: AtomicBool = AtomicBool::new(false);
/// To the hook thread: install the mouse hook (`wparam` 1) or remove it.
const MSG_MOUSE: u32 = WM_APP + 6;

static COLORS: AtomicBool = AtomicBool::new(true);

/// Win+Shift+C is the color picker's, or Windows'.
pub fn set_color_picker(on: bool) {
    COLORS.store(on, Ordering::SeqCst);
}

static PRINT_SCREEN: AtomicBool = AtomicBool::new(true);

/// Something plays that the media keys can be for.
static MEDIA: AtomicBool = AtomicBool::new(false);

/// The keys for play, next and stop are the dock's while something plays that Windows knows
/// of; else the program's that listens for them itself, as older players do.
pub fn set_media(on: bool) {
    MEDIA.store(on, Ordering::SeqCst);
}

static LOCK_KEYS: AtomicBool = AtomicBool::new(false);

/// The Windows key does nothing while a game is in front.
static GAMES_NO_WIN: AtomicBool = AtomicBool::new(false);
/// What became of the press of each Windows key (left, right): [`lock_win`]'s `held`.
static WIN_HELD: [AtomicU8; 2] = [AtomicU8::new(0), AtomicU8::new(0)];

/// The Windows keys do nothing while a fullscreen game is in front (`keys.win_off_in_games`),
/// Win+ shortcuts included, as keyboards' game mode does; else the game and Windows have them.
pub fn set_off_in_games(on: bool) {
    GAMES_NO_WIN.store(on, Ordering::SeqCst);
}

/// Whether a press or release of a Windows key is swallowed (pure; unit tested). `game`: it
/// is off in the game in front. `held` is what became of its press (0 none, 1 passed on, 2
/// swallowed): a release goes where its press went, and a repeat as the first press did, so
/// Windows never sees the key go down without coming up again.
fn lock_win(pressed: bool, game: bool, held: &mut u8) -> bool {
    match (pressed, *held) {
        (true, 0) => {
            *held = if game { 2 } else { 1 };
            game
        }
        (true, h) => h == 2,
        (false, h) => {
            *held = 0;
            h == 2
        }
    }
}

/// Tells when Caps Lock or Num Lock is pressed ([`Action::LockKey`]).
pub fn set_lock_keys(on: bool) {
    LOCK_KEYS.store(on, Ordering::SeqCst);
}

/// Print Screen is the screenshot tool's, or Windows'.
pub fn set_print_screen(on: bool) {
    PRINT_SCREEN.store(on, Ordering::SeqCst);
}

/// Takes Ctrl+Alt and the wheel over a title bar, or leaves them to apps.
pub fn set_extras(on: bool) {
    EXTRAS.store(on, Ordering::SeqCst);
}

/// Tell when keys were pressed that change the keyboard's language.
static LANGUAGES: AtomicBool = AtomicBool::new(false);
/// The desktop shows until the Windows key is let go.
static PEEKING: AtomicBool = AtomicBool::new(false);

/// Tells the dock of Alt+Shift, Ctrl+Shift and Win+Space, where there is more than one
/// keyboard to change between. The keys stay Windows'.
pub fn set_languages(on: bool) {
    LANGUAGES.store(on, Ordering::SeqCst);
}

/// Whether letting go of this key may have changed the keyboard's language.
fn changes_language(vk: u32, shift: bool, alt: bool, ctrl: bool, win: bool) -> bool {
    match vk {
        0x10 | 0xA0 | 0xA1 => alt || ctrl,
        0x11 | 0x12 | 0xA2..=0xA5 => shift,
        0x20 => win,
        _ => false,
    }
}

/// Takes Win+Left/Right/Up/Down for window snapping, or leaves them to Windows. On only when
/// Explorer is not running: with it, Windows' Snap (and Snap Assist) is better.
pub fn set_snap(on: bool) {
    SNAP.store(on, Ordering::SeqCst);
}

/// The key left of 1 while Win and it are the terminal's, or 0.
static TERMINAL: AtomicU32 = AtomicU32::new(0);

/// Takes Win and the key left of 1 (` on a US keyboard) for the terminal that slides down,
/// or leaves them to Windows.
/// <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-mapvirtualkeyw>
pub fn set_terminal(on: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK, MapVirtualKeyW};
    // The place of that key, whatever character is on it.
    const LEFT_OF_ONE: u32 = 0x29;
    // SAFETY: a plain query.
    let vk = unsafe { MapVirtualKeyW(LEFT_OF_ONE, MAPVK_VSC_TO_VK) };
    TERMINAL.store(if on { vk } else { 0 }, Ordering::SeqCst);
}
/// `CROWSHELL_DEBUG`: trace the Windows key decisions to stderr.
static TRACE: AtomicBool = AtomicBool::new(false);
static NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static NOTIFY_MSG: AtomicU32 = AtomicU32::new(0);

/// The running hook. Dropping it removes the hook (Windows also drops it with the process).
pub struct WinKey {
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WinKey {
    /// Installs the hook; `msg` is posted to `notify` with an [`Action`] in `wparam`.
    pub fn start(notify: Win, msg: u32) -> crate::Result<Self> {
        NOTIFY_HWND.store(notify.hwnd().raw().0 as isize, Ordering::SeqCst);
        TRACE.store(
            std::env::var_os("CROWSHELL_DEBUG").is_some(),
            Ordering::SeqCst,
        );
        NOTIFY_MSG.store(msg, Ordering::SeqCst);
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = LoneWin::new();
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let thread = std::thread::Builder::new()
            .name("win-key".into())
            .spawn(move || run(tx))
            .map_err(|_| crate::Error::from_thread())?;
        if rx.recv() != Ok(true) {
            let _ = thread.join();
            return Err(crate::Error::from_thread());
        }
        Ok(Self {
            thread: Some(thread),
        })
    }

    /// On or off (setting `dock.win_key`); off, every key goes to Windows.
    pub fn set_enabled(&self, on: bool) {
        ENABLED.store(on, Ordering::SeqCst);
        if !on {
            *STATE.lock().unwrap_or_else(|e| e.into_inner()) = LoneWin::new();
        }
    }

    /// A fullscreen app is in front (the dock is hidden): the key goes to Windows.
    pub fn set_fullscreen(&self, on: bool) {
        FULLSCREEN.store(on, Ordering::SeqCst);
    }
}

impl Drop for WinKey {
    fn drop(&mut self) {
        let tid = HOOK_THREAD.swap(0, Ordering::SeqCst);
        if tid != 0 {
            // SAFETY: a plain message to our hook thread.
            let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0)) };
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(tx: std::sync::mpsc::Sender<bool>) {
    let mut msg = MSG::default();
    // SAFETY: creates this thread's message queue before its id is published.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
    }
    // SAFETY: plain query.
    let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    // Every key waits for this thread, and Windows removes the hook of one that lets it wait
    // too often, as a busy PC would: it goes before what works. It only ever does little.
    // <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setthreadpriority>
    // SAFETY: this thread's own handle and a plain value.
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
        };
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    // SAFETY: a global low-level hook in this process (no module injection); removed below.
    let hook = match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) } {
        Ok(h) => h,
        Err(_) => {
            let _ = tx.send(false);
            return;
        }
    };
    HOOK_THREAD.store(tid, Ordering::SeqCst);
    let _ = tx.send(true);
    let _away = SwitchedAway::watch();
    let mut mouse: Option<windows::Win32::UI::WindowsAndMessaging::HHOOK> = None;
    // SAFETY: a standard message loop; work is handed to short threads so the hook stays free.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                MSG_OPEN => {
                    let a = msg.wParam.0;
                    spawn(move || {
                        send(&[(VK_MASK, 0, false, false), (VK_MASK, 0, true, false)]);
                        notify(a);
                    });
                }
                MSG_NOTIFY => notify(msg.wParam.0),
                MSG_MOUSE => {
                    use windows::Win32::UI::WindowsAndMessaging::WH_MOUSE_LL;
                    let on = msg.wParam.0 != 0;
                    if on && mouse.is_none() {
                        mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0).ok();
                        MOUSE.store(mouse.is_some(), Ordering::SeqCst);
                    } else if !on && let Some(h) = mouse.take() {
                        let _ = UnhookWindowsHookEx(h);
                        MOUSE.store(false, Ordering::SeqCst);
                    }
                }
                MSG_COMMIT => {
                    // The masking key, then the Alt release the hook held back, then switch.
                    let (vk, ext) = (msg.wParam.0 as u16, msg.lParam.0 != 0);
                    spawn(move || {
                        send(&[
                            (VK_MASK, 0, false, false),
                            (VK_MASK, 0, true, false),
                            (vk, 0, true, ext),
                        ]);
                        notify(Action::SwitchCommit.to_wparam());
                    });
                }
                MSG_REPLAY => {
                    let (w, l) = (msg.wParam.0, msg.lParam.0 as usize);
                    spawn(move || replay(w, l));
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        let _ = UnhookWindowsHookEx(hook);
        if let Some(h) = mouse {
            let _ = UnhookWindowsHookEx(h);
        }
    }
}

/// Hears of what takes the keyboard to where the hook hears nothing of it: Windows' own
/// desktop (an administrator's question, Ctrl+Alt+Del, the lock screen), and windows of
/// programs that run as an administrator. A key held meanwhile is let go unheard.
/// <https://learn.microsoft.com/en-us/windows/win32/winauto/event-constants>
struct SwitchedAway([HWINEVENTHOOK; 2]);

impl SwitchedAway {
    /// On the hook's thread, which runs a message loop.
    fn watch() -> Self {
        Self(
            [EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_FOREGROUND].map(|e| {
                // SAFETY: an out-of-context hook with a static callback, removed on drop. One that
                // can't be had is null, and then nothing is heard.
                unsafe { SetWinEventHook(e, e, None, Some(away), 0, 0, WINEVENT_OUTOFCONTEXT) }
            }),
        )
    }
}

impl Drop for SwitchedAway {
    fn drop(&mut self) {
        for h in self.0.iter().filter(|h| !h.is_invalid()) {
            // SAFETY: a hook of this thread's, removed once.
            let _ = unsafe { UnhookWinEvent(*h) };
        }
    }
}

unsafe extern "system" fn away(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let win = || STATE.lock().unwrap_or_else(|e| e.into_inner());
    let alt = || SWITCH.lock().unwrap_or_else(|e| e.into_inner());
    let held = win().down.is_some();
    if !held && !alt().active() {
        return;
    }
    if event == EVENT_SYSTEM_FOREGROUND && foreground_accepts_input() {
        return;
    }
    win().forget();
    if alt().forget() {
        notify(Action::SwitchCancel.to_wparam());
    }
    if PEEKING.swap(false, Ordering::SeqCst) {
        notify(Action::PeekEnd.to_wparam());
    }
}

/// Only while Ctrl and Alt are held: the wheel over a title bar.
unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{MSLLHOOKSTRUCT, WM_MOUSEWHEEL};
    if code == HC_ACTION as i32 {
        let held = key_held(VK_CONTROL) && key_held(VK_MENU);
        if !held {
            // The keys were let go where no hook hears it (the lock screen).
            let tid = HOOK_THREAD.load(Ordering::SeqCst);
            // SAFETY: a plain message to our hook thread.
            let _ = unsafe { PostThreadMessageW(tid, MSG_MOUSE, WPARAM(0), LPARAM(0)) };
        } else if wp.0 as u32 == WM_MOUSEWHEEL {
            // SAFETY: for HC_ACTION, lParam points at an MSLLHOOKSTRUCT for the call's
            // duration.
            let info = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
            if let Some(h) = crate::otherwin::titled_at(info.pt.x, info.pt.y) {
                let up = (info.mouseData >> 16) as i16 > 0;
                let a = if up { Action::FadeIn } else { Action::FadeOut };
                notify_about(a.to_wparam(), h.to_param() as isize);
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn spawn(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("win-key-work".into())
        .spawn(f);
}

fn notify(what: usize) {
    notify_about(what, 0);
}

fn notify_about(what: usize, lparam: isize) {
    let hwnd = NOTIFY_HWND.load(Ordering::SeqCst);
    let msg = NOTIFY_MSG.load(Ordering::SeqCst);
    // SAFETY: a plain posted message; a stale window makes it fail harmlessly.
    let _ = unsafe {
        PostMessageW(
            Some(windows::Win32::Foundation::HWND(hwnd as *mut _)),
            msg,
            WPARAM(what),
            LPARAM(lparam),
        )
    };
}

unsafe extern "system" fn keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points at a KBDLLHOOKSTRUCT for the call's duration.
        let info = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if info.dwExtraInfo != OWN_INPUT {
            let pressed = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let tid = HOOK_THREAD.load(Ordering::SeqCst);
            // The Windows keys, off in a game: before anything else looks at them.
            if info.vkCode == VK_LWIN || info.vkCode == VK_RWIN {
                let side = &WIN_HELD[usize::from(info.vkCode == VK_RWIN)];
                let game = GAMES_NO_WIN.load(Ordering::SeqCst)
                    && FULLSCREEN.load(Ordering::SeqCst)
                    && dock_responding();
                let mut held = side.load(Ordering::SeqCst);
                let swallow = lock_win(pressed, game, &mut held);
                side.store(held, Ordering::SeqCst);
                if swallow {
                    return LRESULT(1);
                }
            }
            // Ctrl and Alt: the mouse is listened to until one of them is let go.
            let code = info.vkCode;
            let (ctrl, alt) = (
                matches!(code, 0x11 | 0xA2 | 0xA3),
                matches!(code, 0x12 | 0xA4 | 0xA5),
            );
            if ctrl || alt {
                let other = if ctrl { VK_MENU } else { VK_CONTROL };
                let want = pressed && key_held(other) && EXTRAS.load(Ordering::Relaxed);
                if want != MOUSE.load(Ordering::Relaxed) {
                    // SAFETY: a plain message to our hook thread.
                    let _ = unsafe {
                        PostThreadMessageW(tid, MSG_MOUSE, WPARAM(want.into()), LPARAM(0))
                    };
                }
            }
            if !pressed
                && matches!(code, 0x14 | 0x90) // VK_CAPITAL, VK_NUMLOCK
                && LOCK_KEYS.load(Ordering::Relaxed)
            {
                let key = WPARAM(Action::LockKey.to_wparam());
                // SAFETY: a plain message to our hook thread.
                let _ = unsafe { PostThreadMessageW(tid, MSG_NOTIFY, key, LPARAM(0)) };
            }
            // Volume and media keys: the dock applies them and shows its pop-up. Presses (and
            // auto-repeats) are posted; releases are swallowed too.
            if let Some(a) = Action::for_media_key(info.vkCode)
                && (matches!(code, 0xAD..=0xAF) || MEDIA.load(Ordering::SeqCst))
                && ENABLED.load(Ordering::SeqCst)
                && dock_responding()
            {
                if pressed {
                    win_used();
                    // SAFETY: a plain message to our hook thread.
                    let _ = unsafe {
                        PostThreadMessageW(tid, MSG_NOTIFY, WPARAM(a.to_wparam()), LPARAM(0))
                    };
                }
                return LRESULT(1);
            }
            // The browser's key and the one to search with, which Explorer answers.
            if let Some(a) = Action::for_browser_key(code)
                && SNAP.load(Ordering::SeqCst)
                && ENABLED.load(Ordering::SeqCst)
                && !FULLSCREEN.load(Ordering::SeqCst)
                && dock_responding()
                && !browser_in_front()
            {
                if pressed {
                    let w = WPARAM(a.to_wparam());
                    // SAFETY: a plain message to our hook thread.
                    let _ = unsafe { PostThreadMessageW(tid, MSG_OPEN, w, LPARAM(0)) };
                }
                return LRESULT(1);
            }
            // Print Screen (without Alt or Ctrl, which stay Windows'): the screenshot tool. With
            // Win, a picture of everything at once, in a game too where Explorer isn't there
            // for it.
            let whole = info.vkCode == 0x2C
                && (win_held() || key_held(VIRTUAL_KEY(VK_LWIN as u16)))
                && (SNAP.load(Ordering::SeqCst) || !FULLSCREEN.load(Ordering::SeqCst));
            if info.vkCode == 0x2C
                && (whole
                    || PRINT_SCREEN.load(Ordering::SeqCst) && !FULLSCREEN.load(Ordering::SeqCst))
                && ENABLED.load(Ordering::SeqCst)
                && !key_held(VK_MENU)
                && !key_held(VK_CONTROL)
                && dock_responding()
            {
                if pressed {
                    let (a, how) = match whole {
                        true => (Action::ScreenNow, MSG_NOTIFY),
                        false => (Action::Screenshot, MSG_OPEN),
                    };
                    win_used();
                    let w = WPARAM(a.to_wparam());
                    // SAFETY: a plain message to our hook thread.
                    let _ = unsafe { PostThreadMessageW(tid, how, w, LPARAM(0)) };
                }
                return LRESULT(1);
            }
            if !pressed && LANGUAGES.load(Ordering::Relaxed) {
                use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_RWIN};
                let win = key_held(VK_LWIN) || key_held(VK_RWIN);
                let (shift, alt, ctrl) =
                    (key_held(VK_SHIFT), key_held(VK_MENU), key_held(VK_CONTROL));
                if changes_language(info.vkCode, shift, alt, ctrl, win) {
                    let w = WPARAM(Action::Language.to_wparam());
                    // SAFETY: a plain message to our hook thread.
                    let _ = unsafe { PostThreadMessageW(tid, MSG_NOTIFY, w, LPARAM(0)) };
                }
            }
            // Ctrl+Esc and Ctrl+Alt+Tab, which Windows leaves to Explorer.
            let chord = match info.vkCode {
                VK_ESC if !key_held(VK_SHIFT) && !key_held(VK_MENU) => Some(Action::Launcher),
                VK_TAB if key_held(VK_MENU) => Some(Action::SwitchStay),
                _ => None,
            };
            if let Some(a) = chord
                && key_held(VK_CONTROL)
                && SNAP.load(Ordering::SeqCst)
                && ENABLED.load(Ordering::SeqCst)
                && !FULLSCREEN.load(Ordering::SeqCst)
                && dock_responding()
            {
                if pressed {
                    let w = WPARAM(a.to_wparam());
                    // SAFETY: a plain message to our hook thread.
                    let _ = unsafe { PostThreadMessageW(tid, MSG_OPEN, w, LPARAM(0)) };
                }
                return LRESULT(1);
            }
            // The window switcher (Alt+Tab).
            {
                let mut sw = SWITCH.lock().unwrap_or_else(|e| e.into_inner());
                let alt_down =
                    info.flags.0 & windows::Win32::UI::WindowsAndMessaging::LLKHF_ALTDOWN.0 != 0;
                let starting = !sw.active() && pressed && info.vkCode == VK_TAB && alt_down;
                let take_over = starting
                    && ENABLED.load(Ordering::SeqCst)
                    && !FULLSCREEN.load(Ordering::SeqCst)
                    && !key_held(VK_CONTROL)
                    && !key_held(windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN)
                    && !key_held(windows::Win32::UI::Input::KeyboardAndMouse::VK_RWIN)
                    && dock_responding()
                    && foreground_accepts_input();
                let v = sw.key(
                    info.vkCode,
                    pressed,
                    alt_down,
                    key_held(VK_SHIFT),
                    take_over,
                );
                drop(sw);
                // SAFETY: plain messages to our hook thread.
                let post = |m: u32, w: usize, l: isize| unsafe {
                    PostThreadMessageW(tid, m, WPARAM(w), LPARAM(l)).is_ok()
                };
                match v {
                    SwitchVerdict::NotMine => {}
                    SwitchVerdict::Swallow => return LRESULT(1),
                    SwitchVerdict::Do(a) => {
                        post(MSG_OPEN, a.to_wparam(), 0);
                        return LRESULT(1);
                    }
                    SwitchVerdict::Commit => {
                        let ext = usize::from(info.flags.0 & LLKHF_EXTENDED.0 != 0);
                        post(MSG_COMMIT, info.vkCode as usize, ext as isize);
                        return LRESULT(1);
                    }
                }
            }
            let is_win = info.vkCode == VK_LWIN || info.vkCode == VK_RWIN;
            let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
            let fresh = is_win && pressed && state.down.is_none();
            let enabled = ENABLED.load(Ordering::SeqCst);
            let take_over = fresh
                && enabled
                && !FULLSCREEN.load(Ordering::SeqCst)
                && !modifiers_held()
                && dock_responding()
                && foreground_accepts_input();
            let held = state.down.unwrap_or(0);
            // Ctrl+Shift+Esc opens Tasks instead of Task Manager, in a game too.
            let tasks_chord = pressed
                && info.vkCode == 0x1B
                && state.down.is_none()
                && enabled
                && key_held(VK_CONTROL)
                && key_held(VK_SHIFT)
                && !key_held(VK_MENU)
                && dock_responding();
            // Win+Alt+R films the screen, or stops; in a game too.
            let film_chord = pressed
                && info.vkCode == 0x52
                && enabled
                && (state.down.is_some()
                    || key_held(VIRTUAL_KEY(VK_LWIN as u16))
                    || key_held(VIRTUAL_KEY(VK_RWIN as u16)))
                && key_held(VK_MENU)
                && !key_held(VK_CONTROL)
                && dock_responding();
            let was_down = state.down;
            state.shift_before = key_held(VK_SHIFT);
            let verdict = if tasks_chord {
                state.take_chord(info.vkCode)
            } else if film_chord {
                state.take_film(info.vkCode)
            } else {
                state.key(info.vkCode, pressed, take_over)
            };
            if TRACE.load(Ordering::Relaxed) && (is_win || was_down.is_some()) {
                eprintln!(
                    "winkey: vk={:#x} {} held={:?} fresh={fresh} take_over={take_over}                      [enabled={enabled} fullscreen={} mods={} dock={} fg={}] -> {verdict:?}",
                    info.vkCode,
                    if pressed { "down" } else { "up" },
                    was_down,
                    FULLSCREEN.load(Ordering::SeqCst),
                    modifiers_held(),
                    dock_responding(),
                    foreground_accepts_input(),
                );
            }
            drop(state);
            // SAFETY: plain messages to our hook thread.
            let post = |m: u32, w: usize, l: isize| unsafe {
                PostThreadMessageW(tid, m, WPARAM(w), LPARAM(l)).is_ok()
            };
            match verdict {
                Verdict::Do(Action::Peek) => PEEKING.store(true, Ordering::SeqCst),
                _ if is_win && !pressed && PEEKING.swap(false, Ordering::SeqCst) => {
                    post(MSG_NOTIFY, Action::PeekEnd.to_wparam(), 0);
                }
                _ => {}
            }
            let swallow = match verdict {
                Verdict::Pass => false,
                Verdict::Swallow => true,
                Verdict::Do(a) => {
                    post(MSG_OPEN, a.to_wparam(), 0) || a != Action::Launcher || {
                        // The hook thread is gone: give Windows its key back.
                        post(
                            MSG_REPLAY,
                            held as usize | (held as usize) << 8 | 1 << 16,
                            0,
                        );
                        true
                    }
                }
                Verdict::ReplayWinThen => {
                    let up = usize::from(!pressed);
                    let ext = usize::from(info.flags.0 & LLKHF_EXTENDED.0 != 0);
                    post(
                        MSG_REPLAY,
                        held as usize | (info.vkCode as usize) << 8 | up << 16,
                        (info.scanCode as usize | ext << 16) as isize,
                    )
                }
                Verdict::ReplayWinShiftThen(shift) => {
                    let up = usize::from(!pressed);
                    let ext = usize::from(info.flags.0 & LLKHF_EXTENDED.0 != 0);
                    post(
                        MSG_REPLAY,
                        held as usize
                            | (info.vkCode as usize) << 8
                            | up << 16
                            | (shift as usize & 0xFF) << 24,
                        (info.scanCode as usize | ext << 16) as isize,
                    )
                }
            };
            if swallow {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// A key that was taken is no reason for the launcher when Win is let go.
fn win_used() {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).used();
}

/// Win is held, whether or not Windows knows.
fn win_held() -> bool {
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.down.is_some()
}

/// The window in front is a browser's, which has the browser's keys for itself.
fn browser_in_front() -> bool {
    crate::hwnd::foreground().is_some_and(is_browser)
}

/// Whether this is the window of a browser, or of an app made of one.
pub fn is_browser(h: crate::Hwnd) -> bool {
    matches!(
        h.class_name().as_str(),
        "Chrome_WidgetWin_1" | "MozillaWindowClass"
    )
}

/// The dock answers messages (a hung dock could not open the launcher).
fn dock_responding() -> bool {
    let hwnd = NOTIFY_HWND.load(Ordering::SeqCst);
    // SAFETY: a plain query on a window handle; a stale one reports not hung.
    hwnd != 0
        && !unsafe {
            windows::Win32::UI::WindowsAndMessaging::IsHungAppWindow(
                windows::Win32::Foundation::HWND(hwnd as *mut _),
            )
        }
        .as_bool()
}

fn key_held(k: VIRTUAL_KEY) -> bool {
    // SAFETY: plain query.
    (unsafe { GetAsyncKeyState(k.0 as i32) } as u16) & 0x8000 != 0
}

fn modifiers_held() -> bool {
    [VK_CONTROL, VK_MENU].into_iter().any(key_held)
}

/// Only when our replayed keys can reach the foreground window (UIPI drops input into an
/// elevated one from a normal process).
fn foreground_accepts_input() -> bool {
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    fn elevated(process: HANDLE) -> Option<bool> {
        let mut token = HANDLE::default();
        // SAFETY: a query-only token handle, closed below.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        // SAFETY: `info` is the size passed; the token is live.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&mut info as *mut TOKEN_ELEVATION).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
        };
        // SAFETY: closes the token opened above.
        let _ = unsafe { CloseHandle(token) };
        ok.ok().map(|_| info.TokenIsElevated != 0)
    }
    // SAFETY: plain queries; the process handle is closed below.
    unsafe {
        if elevated(GetCurrentProcess()) == Some(true) {
            return true;
        }
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return true;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let answer = elevated(process) == Some(false);
        let _ = CloseHandle(process);
        answer
    }
}

/// (vk, scan, key up, extended)
fn send(keys: &[(u16, u16, bool, bool)]) {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(vk, scan, up, ext)| {
            let mut flags = KEYBD_EVENT_FLAGS(0);
            if up {
                flags |= KEYEVENTF_KEYUP;
            }
            if ext {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(vk),
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: OWN_INPUT,
                    },
                },
            }
        })
        .collect();
    // SAFETY: a slice of complete INPUT records.
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

/// The held-back Win press, then the key that made it a shortcut. When both are the same Win
/// key (the launcher could not be told) it is a press and release.
fn replay(w: usize, l: usize) {
    let win = (w & 0xFF) as u16;
    let key = ((w >> 8) & 0xFF) as u16;
    let up = (w >> 16) & 1 == 1;
    let shift = ((w >> 24) & 0xFF) as u16;
    let scan = (l & 0xFFFF) as u16;
    let ext = (l >> 16) & 1 == 1;
    if key == win {
        send(&[(win, 0, false, true), (win, 0, true, true)]);
    } else if shift != 0 {
        send(&[
            (win, 0, false, true),
            (shift, 0, false, false),
            (key, scan, up, ext),
        ]);
    } else {
        send(&[(win, 0, false, true), (key, scan, up, ext)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_key_is_off_in_games_and_never_stays_down() {
        let mut held = 0;
        // In a game: press, repeats and release are all swallowed.
        assert!(lock_win(true, true, &mut held));
        assert!(lock_win(true, true, &mut held));
        assert!(lock_win(false, true, &mut held));
        assert_eq!(held, 0);
        // Elsewhere: nothing is.
        assert!(!lock_win(true, false, &mut held));
        assert!(!lock_win(false, false, &mut held));
        // Pressed before the game came in front: its repeats and release go on to Windows,
        // which saw it go down.
        assert!(!lock_win(true, false, &mut held));
        assert!(!lock_win(true, true, &mut held));
        assert!(!lock_win(false, true, &mut held));
        // Pressed in the game, let go after it: Windows never saw it, nor sees it go up.
        assert!(lock_win(true, true, &mut held));
        assert!(lock_win(false, false, &mut held));
        assert_eq!(held, 0);
    }

    #[test]
    fn alt_tab_opens_steps_and_commits() {
        let mut a = AltTab::new();
        // Alt alone (no session): not the switcher's.
        assert_eq!(
            a.key(VK_LALT, true, true, false, false),
            SwitchVerdict::NotMine
        );
        // Alt+Tab, Tab, Shift+Tab, release Alt.
        assert_eq!(
            a.key(VK_TAB, true, true, false, true),
            SwitchVerdict::Do(Action::SwitchOpenNext)
        );
        assert_eq!(
            a.key(VK_TAB, false, true, false, true),
            SwitchVerdict::Swallow
        );
        assert_eq!(
            a.key(VK_TAB, true, true, false, true),
            SwitchVerdict::Do(Action::SwitchNext)
        );
        assert_eq!(
            a.key(VK_TAB, false, true, false, true),
            SwitchVerdict::Swallow
        );
        assert_eq!(
            a.key(VK_TAB, true, true, true, true),
            SwitchVerdict::Do(Action::SwitchPrev)
        );
        assert_eq!(
            a.key(VK_TAB, false, true, true, true),
            SwitchVerdict::Swallow
        );
        assert_eq!(
            a.key(VK_LALT, false, false, false, true),
            SwitchVerdict::Commit
        );
        assert!(!a.active());
        // Not taken over (fullscreen game): Alt+Tab goes to Windows.
        assert_eq!(
            a.key(VK_TAB, true, true, false, false),
            SwitchVerdict::NotMine
        );
        assert_eq!(
            a.key(VK_TAB, false, true, false, false),
            SwitchVerdict::NotMine
        );
        // Esc cancels; Alt's release then passes.
        assert_eq!(
            a.key(VK_TAB, true, true, false, true),
            SwitchVerdict::Do(Action::SwitchOpenNext)
        );
        assert_eq!(
            a.key(VK_TAB, false, true, false, true),
            SwitchVerdict::Swallow
        );
        assert_eq!(
            a.key(VK_ESC, true, true, false, true),
            SwitchVerdict::Do(Action::SwitchCancel)
        );
        assert_eq!(
            a.key(VK_ESC, false, true, false, true),
            SwitchVerdict::Swallow
        );
        assert_eq!(
            a.key(VK_LALT, false, false, false, true),
            SwitchVerdict::NotMine
        );
    }

    #[test]
    fn actions_round_trip_through_wparam() {
        let all = (0..=47).chain(60..=74).chain(80..=86);
        for w in all.chain(100..=109).chain(120..=129) {
            let a = Action::from_wparam(w).expect("a known action");
            assert_eq!(a.to_wparam(), w);
        }
        assert_eq!(Action::from_wparam(50), Some(Action::ColorPicker));
        assert_eq!(Action::ColorPicker.to_wparam(), 50);
        assert_eq!(Action::for_shift_key(0x43), Some(Action::ColorPicker));
        assert_eq!(Action::from_wparam(48), None);
        assert_eq!(Action::for_key(0x33), Some(Action::DockApp(2)));
        assert_eq!(Action::for_key(0x30), Some(Action::DockApp(9)));
        assert_eq!(Action::for_key(0x44), Some(Action::ShowDesktop));
        assert_eq!(Action::for_key(0xBB), Some(Action::MagnifyIn));
    }

    /// Print Screen is the dock's before it comes to the detector: Win+Print Screen is no Win
    /// alone.
    #[test]
    fn a_key_taken_elsewhere_is_no_lone_win() {
        let mut w = LoneWin::new();
        assert_eq!(w.key(VK_LWIN, true, true), Verdict::Swallow);
        w.used();
        assert_eq!(w.key(VK_LWIN, false, true), Verdict::Swallow);
        // And says nothing about the next time.
        w.used();
        assert_eq!(w.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(w.key(VK_LWIN, false, true), Verdict::Do(Action::Launcher));
    }

    #[test]
    fn rows_and_closing_while_switching() {
        let mut a = AltTab::new();
        assert_eq!(
            a.key(VK_UP, true, true, false, true),
            SwitchVerdict::NotMine
        );
        a.key(VK_TAB, true, true, false, true);
        for (k, action) in [
            (VK_UP, Action::SwitchUp),
            (VK_DOWN, Action::SwitchDown),
            (VK_DEL, Action::SwitchClose),
        ] {
            let down = a.key(k, true, true, false, true);
            assert_eq!(down, SwitchVerdict::Do(action));
            let up = a.key(k, false, true, false, true);
            assert_eq!(up, SwitchVerdict::Swallow);
        }
        assert!(a.active());
    }

    #[test]
    fn keys_that_change_the_language() {
        assert!(changes_language(0xA4, true, false, false, false)); // Alt, Shift held
        assert!(changes_language(0xA0, false, true, false, false)); // Shift, Alt held
        assert!(changes_language(0x20, false, false, false, true)); // Win+Space
        assert!(!changes_language(0xA0, false, false, false, false));
        assert!(!changes_language(0x41, true, true, true, true));
    }

    #[test]
    fn lone_win_opens_and_shortcuts_replay() {
        let mut s = LoneWin::new();
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow); // auto-repeat
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Do(Action::Launcher));
        // Win+P: Windows' shortcut, the P press replays Win first; the rest passes.
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(0x50, true, true), Verdict::ReplayWinThen);
        assert_eq!(s.key(0x50, false, true), Verdict::Pass);
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Pass);
        // Win+E: CrowShell's; E and the Win release are swallowed, no launcher.
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(0x45, true, true), Verdict::Do(Action::Files));
        assert_eq!(s.key(0x45, false, true), Verdict::Swallow);
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Swallow);
        // Not taken over (fullscreen, modifier, off): everything passes, E included.
        assert_eq!(s.key(VK_RWIN, true, false), Verdict::Pass);
        assert_eq!(s.key(0x45, true, false), Verdict::Pass);
        assert_eq!(s.key(0x45, false, false), Verdict::Pass);
        assert_eq!(s.key(VK_RWIN, false, false), Verdict::Pass);
        // Win+Shift+S: Shift is held back with Win; S opens the screenshot tool; every
        // release is swallowed.
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(0xA0, true, true), Verdict::Swallow);
        assert_eq!(s.key(0xA0, true, true), Verdict::Swallow); // auto-repeat
        assert_eq!(s.key(0x53, true, true), Verdict::Do(Action::Screenshot));
        assert_eq!(s.key(0x53, false, true), Verdict::Swallow);
        assert_eq!(s.key(0xA0, false, true), Verdict::Swallow);
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Swallow);
        // Win+Shift+Left: Windows'; Win and Shift are replayed before Left.
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(0xA1, true, true), Verdict::Swallow);
        assert_eq!(s.key(0x25, true, true), Verdict::ReplayWinShiftThen(0xA1));
        assert_eq!(s.key(0x25, false, true), Verdict::Pass);
        assert_eq!(s.key(0xA1, false, true), Verdict::Pass);
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Pass);
        // Ctrl+Shift+Esc.
        assert_eq!(s.take_chord(0x1B), Verdict::Do(Action::Tasks));
        // Alt, Win, R: a film, and neither Run nor the launcher.
        let mut f = LoneWin::new();
        assert_eq!(f.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(f.take_film(0x52), Verdict::Do(Action::FilmNow));
        assert_eq!(f.key(0x52, false, true), Verdict::Swallow);
        assert_eq!(f.key(VK_LWIN, false, true), Verdict::Swallow);
        assert_eq!(s.key(0x1B, false, false), Verdict::Swallow);
    }

    #[test]
    fn win_l_locks_and_the_next_win_press_is_a_new_one() {
        let mut s = LoneWin::new();
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(VK_L, true, true), Verdict::Do(Action::Lock));
        // L and Win are let go on the lock screen; after it:
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Do(Action::Launcher));
        // The same where the key is Windows' (a fullscreen app).
        assert_eq!(s.key(VK_LWIN, true, false), Verdict::Pass);
        assert_eq!(s.key(VK_L, true, false), Verdict::Pass);
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Do(Action::Launcher));
    }

    /// Win or Alt let go while an administrator's question is on the screen: nobody tells.
    #[test]
    fn keys_let_go_unheard_are_not_held_for_good() {
        let mut w = LoneWin::new();
        w.key(VK_LWIN, true, true);
        assert_eq!(w.key(0x31, true, false), Verdict::Do(Action::DockApp(0)));
        // Every key is a shortcut, until it is forgotten.
        assert_eq!(w.key(0x41, true, false), Verdict::Do(Action::QuickSettings));
        w.forget();
        assert_eq!(w.key(0x41, true, false), Verdict::Pass);
        assert_eq!(w.key(VK_LWIN, false, false), Verdict::Pass);
        assert_eq!(w.key(VK_LWIN, true, true), Verdict::Swallow);

        let mut a = AltTab::new();
        a.key(VK_TAB, true, true, false, true);
        assert_eq!(
            a.key(0x41, true, false, false, false),
            SwitchVerdict::Swallow
        );
        assert!(a.forget() && !a.forget());
        assert_eq!(
            a.key(0x41, true, false, false, false),
            SwitchVerdict::NotMine
        );
    }

    #[test]
    fn shift_may_be_pressed_before_win() {
        let mut s = LoneWin::new();
        s.shift_before = true; // Windows saw it go down
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(0x53, true, true), Verdict::Do(Action::Screenshot));
        assert_eq!(s.key(0x53, false, true), Verdict::Swallow);
        assert_eq!(s.key(0xA0, false, true), Verdict::Pass);
        assert_eq!(s.key(VK_LWIN, false, true), Verdict::Swallow);
        // Win+Shift+E is not Win+E: Windows gets Win (it has Shift) and E.
        assert_eq!(s.key(VK_LWIN, true, true), Verdict::Swallow);
        assert_eq!(s.key(0x45, true, true), Verdict::ReplayWinThen);
    }
}
