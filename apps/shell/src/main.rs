//! CrowShell shell process. For now: the floating dock (spec §5, M1), styled after Lucent.
//!
//! The dock runs in place of the stock taskbar while Explorer runs (compatibility mode): the
//! taskbar is set to auto-hide and hidden, and restored on exit, by Ctrl+Alt+Shift+R, or after a
//! crash at the next start (see `stock_taskbar`). The dock reserves its band as an appbar, so
//! maximized windows stop above it. The session's shell (Winlogon) configuration is not changed.
//!
//! - Start tile, one tile per running app (windows grouped by executable) with running dots,
//!   a calendar card and a clock card. Tooltips name the app under the cursor.
//! - Click an app to bring it forward; click the app in front to minimize it, or to cycle
//!   through its windows. Right-click an app for its menu (new window, pin, close) and the
//!   clock for date settings and Quit.
//! - The bar is a shaped layered window: blurred wallpaper glass, tint, hairline border and
//!   a soft shadow, drawn with Direct2D in software (no GPU driver in the process).
//! - Event-driven: WinEvents for windows, appbar notifications for layout, one one-shot timer
//!   per minute for the clock.
//!
//! ```text
//! crowshell                    # run the dock in place of the taskbar
//! crowshell --keep-taskbar     # run the dock above the stock taskbar
//! crowshell --restore-taskbar  # put the stock taskbar back (after a crash) and exit
//! crowshell --show-windows     # shows windows that a dock that crashed left hidden
//! crowshell --supervise        # run the dock and start it again if it crashes (sign-in)
//! crowshell --early            # the same from a task at sign-in, before Explorer is there
//! crowshell --shell            # the same in place of Explorer (see `as_shell`)
//! crowshell --unshell          # Explorer is what Windows starts again
//! crowshell --measure 30       # what the dock costs: hidden, beside the running one
//! crowshell --list-apps 40     # (for the dock itself: see `app_list`)
//! crowshell --snapshot out.png # render the dock over the wallpaper to a PNG and exit
//! crowshell --snapshot-launcher out.png [query]  # the same for the launcher
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod aero;
mod alarms;
mod app_list;
mod appear;
mod apps;
mod arrange;
mod as_shell;
mod autohide;
mod autoplan;
mod banner;
mod bar;
mod batteries;
mod calc;
mod calendar_panel;
mod cascade;
mod classic;
mod clip_history;
mod clip_panel;
mod desktops;
mod dock;
mod drag_snap;
mod emoji_data;
mod emoji_panel;
mod emoji_pictures;
mod file_search;
mod flip;
mod foreign;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
mod glass;
mod gpu;
mod in_use;
mod jump;
mod keynav;
mod languages;
mod launcher;
mod layout;
mod marks;
mod measure;
mod mirror;
mod monitor_panel;
mod multitask;
mod notes;
mod numbers;
mod opening;
mod osd;
mod overflow;
mod peek;
mod pins;
mod place;
mod places;
mod plugged;
mod preview;
mod programs;
mod quick;
mod quick_panel;
mod rotate;
mod run_box;
mod search;
mod shortcut_keys;
mod shortcuts;
mod snap;
mod snap_assist;
mod snap_layouts;
mod snapping;
mod snip;
mod space;
mod stock_taskbar;
mod switcher;
mod taskview;
mod theme;
mod tray_icons;
mod tray_panel;
mod tricks;
mod updates;

use std::process::ExitCode;

use as_shell::Way;
use crow_render::{Frame, Image, LayeredSurface, Rect};
use crow_win32::appbar::{self, AppBar, Notification};
use crow_win32::hotkey::{HotKey, Mods};
use crow_win32::monitor::{self, MonitorRects};
use crow_win32::msg::{self, *};
use crow_win32::signin;
use crow_win32::trayhost::Click;
use crow_win32::winevent::{self, WinEventHook};
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, console,
    dpi, trace,
};

use crow_config::{DockDisplay, Edge, Settings};
use crow_ui::menu;
use dock::{Calendar, Dock};
use glass::Glass;
use layout::{Hit, Layout};
use place::{Shape, Spot};
use stock_taskbar::StockTaskbar;
use theme::{GLASS_BLUR, GLASS_SATURATION};

const CLASS: &str = "CrowShell.Dock";
const TOOLTIP_CLASS: &str = "CrowShell.Tooltip";
const LAUNCHER_CLASS: &str = "CrowShell.Launcher";
const MENU_CLASS: &str = "CrowShell.Menu";
const PREVIEW_CLASS: &str = "CrowShell.Preview";
const TRAY_CLASS: &str = "CrowShell.TrayPanel";
const MONITOR_CLASS: &str = "CrowShell.SystemMonitor";
const QUICK_CLASS: &str = "CrowShell.QuickSettings";
const CALENDAR_CLASS: &str = "CrowShell.Calendar";
const CLIP_CLASS: &str = "CrowShell.Clipboard";
const TASKVIEW_CLASS: &str = "CrowShell.TaskView";
const SNIP_CLASS: &str = "CrowShell.Screenshot";
const EMOJI_CLASS: &str = "CrowShell.Emoji";
const MIRROR_CLASS: &str = "CrowShell.DockMirror";
const SWITCHER_CLASS: &str = "CrowShell.Switcher";
const OSD_CLASS: &str = "CrowShell.Osd";
const CLASSIC_CLASS: &str = "CrowShell.ClassicStart";
const RUN_CLASS: &str = "CrowShell.Run";
const FLIP_CLASS: &str = "CrowShell.Flip";
const BANNER_CLASS: &str = "CrowShell.Banner";
/// Samples of PC history kept for the system monitor (2 s each: a minute).
const PC_HISTORY: usize = 30;

// Context menu item ids.
const MI_NEW_WINDOW: usize = 1;
const MI_PIN: usize = 2;
const MI_CLOSE: usize = 3;
const MI_END: usize = 4;
const MI_DATE_SETTINGS: usize = 10;
const MI_TASKS: usize = 12;
const MI_FILES: usize = 13;
const MI_SETTINGS: usize = 14;
const MI_TRAY_OPEN: usize = 20;
const MI_TRAY_QUIT: usize = 21;
const MI_QUIT: usize = 11;
/// Win+X menu items: `MI_WINX + index` into [`WINX`].
const MI_WINX: usize = 100;
const MI_EXPLORER: usize = 1000;

/// The Win+X power menu: glyph, label, what it opens (`crowshell:` a CrowShell app,
/// `admin:` elevated, `launcher`, `session:` a power action), and a separator before it.
const WINX: [(char, &str, &str, bool); 18] = [
    ('\u{E756}', "Terminal", "terminal", false),
    ('\u{E7EF}', "Terminal (Admin)", "terminal-admin", false),
    ('\u{E9D9}', "Tasks", "crowshell:crowshell-tasks.exe", true),
    (
        '\u{E713}',
        "Settings",
        "crowshell:crowshell-settings.exe",
        false,
    ),
    ('\u{EC50}', "Files", "crowshell:crowshell-files.exe", false),
    ('\u{E721}', "Search and run", "launcher", false),
    (
        '\u{E772}',
        "Device Manager",
        "crowshell:crowshell-manage.exe devices",
        true,
    ),
    (
        '\u{EDA2}',
        "Disk Management",
        "crowshell:crowshell-manage.exe disks",
        false,
    ),
    (
        '\u{E7F8}',
        "Manage",
        "crowshell:crowshell-manage.exe",
        false,
    ),
    (
        '\u{E7BA}',
        "Event Viewer",
        "crowshell:crowshell-manage.exe events",
        false,
    ),
    (
        '\u{E839}',
        "Network",
        "crowshell:crowshell-settings.exe network",
        false,
    ),
    (
        '\u{E945}',
        "Power",
        "crowshell:crowshell-settings.exe power",
        false,
    ),
    (
        '\u{E7EE}',
        "Installed apps",
        "crowshell:crowshell-settings.exe apps",
        false,
    ),
    ('\u{E72E}', "Lock", "session:lock", true),
    ('\u{F3B1}', "Sign out", "session:signout", false),
    ('\u{E708}', "Sleep", "session:sleep", false),
    ('\u{E777}', "Restart", "session:restart", false),
    ('\u{E7E8}', "Shut down", "session:shutdown", false),
];

/// The letters of Windows' own Win+X menu, as far as there is the like: after U what to do
/// with the PC.
const WINX_LETTERS: &[(&str, usize)] = &[
    ("i", MI_WINX),
    ("c", MI_WINX),
    ("a", MI_WINX + 1),
    ("t", MI_WINX + 2),
    ("n", MI_WINX + 3),
    ("p", MI_WINX + 3),
    ("e", MI_WINX + 4),
    ("s", MI_WINX + 5),
    ("r", MI_WINX + 5),
    ("m", MI_WINX + 6),
    ("k", MI_WINX + 7),
    ("g", MI_WINX + 8),
    ("v", MI_WINX + 9),
    ("w", MI_WINX + 10),
    ("o", MI_WINX + 11),
    ("f", MI_WINX + 12),
    ("uu", MI_WINX + 17),
    ("ui", MI_WINX + 14),
    ("us", MI_WINX + 15),
    ("ur", MI_WINX + 16),
];

const NOTIFY_WINEVENTS: u32 = WM_APP + 1;
const NOTIFY_APPBAR: u32 = WM_APP + 2;
const RELAYOUT: u32 = WM_APP + 3;
const FRAME: u32 = WM_APP + 4;
const NOTIFY_AUDIO: u32 = WM_APP + 5;
const NOTIFY_MEDIA: u32 = WM_APP + 6;
const NOTIFY_NETWORK: u32 = WM_APP + 7;
/// The tray host's icons changed (ADR-0004).
const NOTIFY_TRAY: u32 = WM_APP + 8;
/// The Windows key was pressed alone (`crow_win32::winkey`).
const NOTIFY_WINKEY: u32 = WM_APP + 9;
/// The window in front started or stopped covering its monitor (`winevent::CoverWatch`).
const COVERED: u32 = WM_APP + 12;
/// Something could not be opened ([`failed`]).
const NOT_OPENED: u32 = WM_APP + 18;

/// The GPU's sensors were read (`gpu::Watch`).
const NOTIFY_SENSORS: u32 = WM_APP + 13;
/// Something else than the dock pinned an app to it.
const PINS_CHANGED: u32 = WM_APP + 14;

/// What can wait until the dock was drawn ([`App::start_later`]).
const LATER: u32 = WM_APP + 200;
/// A thread has found out that the wallpaper is another one ([`App::check_wallpaper`]).
const WALLPAPER_FOUND: u32 = WM_APP + 201;
/// The icon of an app far away was read on a thread ([`App::refresh_apps`]).
const FAR_ICON: u32 = WM_APP + 202;
/// Its app's key, the icon, and the size it was read at.
type FarIcon = (String, Option<crow_win32::shell::Bgra>, u32);
/// The event raised when the dock is seen.
const SHOWN: &str = "Local\\CrowShell.Dock.Shown";
const TIMER_LATER: usize = 26;
/// Explorer did not come.
const TIMER_AWAIT: usize = 27;
const AWAIT_MS: u32 = 20_000;
const LATER_MS: u32 = 1000;

const HOTKEY_RESTORE: i32 = 1;

const TIMER_CLOCK: usize = 1;
const TIMER_PREVIEW_SHOW: usize = 3;
/// PC info sampling (only while the PC info card is on).
const TIMER_PC: usize = 5;
const PC_MS: u32 = 2000;
/// The first time, to have the first numbers soon.
const PC_FIRST_MS: u32 = 300;
const TIMER_PREVIEW_HIDE: usize = 4;
/// One-shot: a background app asked to quit has had time to exit.
const TIMER_TRAY_QUIT: usize = 6;
/// What of the dock is drawn anew.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Part {
    All,
    Pc,
    Clock,
    /// The apps' tiles.
    Tiles,
}

impl Part {
    /// Where it is; `None` is everywhere.
    fn of(self, l: &Layout) -> Option<Rect> {
        match self {
            Part::All => None,
            Part::Pc => Some(l.numbers()),
            Part::Clock => Some(l.clock),
            Part::Tiles => {
                let (first, mut last) = (l.apps.first()?, l.apps.last()?);
                if l.more.w > 0.0 {
                    last = &l.more;
                }
                let (w, h) = (last.right() - first.x, last.bottom() - first.y);
                Some(Rect::new(first.x, first.y, w, h))
            }
        }
    }
}

/// An app tile pressed on the dock; dragging it reorders the apps.
struct Drag {
    /// Where the press was, in bar DIPs; and along the dock.
    from: (f32, f32),
    start_x: f32,
    /// The tile's position now (it moves while dragged).
    index: usize,
    /// Past the threshold: a drag, not a click.
    active: bool,
    pins_changed: bool,
}

/// One-shot, after a clipboard history pick: Ctrl+V once the target window is in front.
const TIMER_PASTE: usize = 7;
/// Whether the band reserved through Explorer took effect.
const TIMER_BAND: usize = 8;
const BAND_CHECK_MS: u32 = 1500;
/// While Night light fades in or out.
const TIMER_NIGHT: usize = 9;
const NIGHT_STEP_MS: u32 = 40;
/// While a window is dragged (without Explorer).
const TIMER_DRAG: usize = 10;
const DRAG_STEP_MS: u32 = 25;
/// Explorer went away: it may be back in a moment (Windows starts it again after a crash).
const TIMER_SHELL: usize = 11;
const SHELL_MS: u32 = 2500;
/// CrowShell's desktop is closing; then Explorer is started.
const TIMER_EXPLORER: usize = 12;
const EXPLORER_MS: u32 = 250;
/// Explorer is closed, when the dock runs without it (`dock.without_explorer`): soon after
/// the dock starts, but not before Explorer had time to start the sign-in's startup apps.
const TIMER_CLOSE: usize = 13;
/// The next wallpaper, while the user lets it change by itself.
const TIMER_WALLPAPER: usize = 14;
/// One-shot: windows were minimized, and have arrived where Windows puts them.
const TIMER_PARK: usize = 15;
const PARK_MS: u32 = 60;
/// One-shot: the desktop is up, the user's gadgets go on it.
const TIMER_GADGETS: usize = 16;
const GADGETS_MS: u32 = 4000;
/// While the desktop or a window being peeked at fades in.
const TIMER_PEEK: usize = 17;
/// Resting on the dock's end peeks at the desktop.
const TIMER_DESKTOP: usize = 18;
/// A dock that hides: it was left, and it is coming or going.
const TIMER_HIDE: usize = 19;
const TIMER_SLIDE: usize = 20;
/// The menu of an app waits for the files that go on it.
const TIMER_JUMP: usize = 21;
/// Something is held over an app on the dock.
const TIMER_HOLD: usize = 22;
/// The next second, while the clock shows seconds (`clock.seconds`).
const TIMER_SECOND: usize = 23;
/// While something on the apps' tiles moves.
const TIMER_MARKS: usize = 60;
/// One-shot: keys that change the keyboard's language were pressed.
const TIMER_LANGUAGE: usize = 61;
/// One-shot, at the sign-in: the services for sound and the network are there by now.
const TIMER_SERVICES: usize = 62;
const SERVICES_MS: u32 = 15_000;
const CLOSE_MS: u32 = 1500;
const CLOSE_AFTER_SIGN_IN: std::time::Duration = std::time::Duration::from_secs(60);
/// The user chose Quit: something must be left on the screen.
static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The supervisor asks whether the dock still works (a registered message): a dock whose
/// handler is running normally answers [`ALIVE`]; one that is stuck inside a handler does not.
const PING: &str = "CrowShell.Ping";
const ALIVE: isize = 0x0C20;
/// The supervisor asks this often, and starts the dock again after this many failures.
const PING_EVERY: std::time::Duration = std::time::Duration::from_secs(10);
const PING_FAILURES: u32 = 3;
const PASTE_DELAY_MS: u32 = 60;
const TRAY_QUIT_MS: u32 = 3000;
const PREVIEW_DELAY_MS: u32 = 450;
const PREVIEW_GRACE_MS: u32 = 250;

/// How long Win+Up brings back what Win+Down minimized.
const SNAP_BACK: std::time::Duration = std::time::Duration::from_secs(4);

/// Margin around the tooltip box for its shadow, in DIPs.
const TIP_MARGIN: f32 = 12.0;

/// Does something on a thread while the dock is made.
fn aside<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<std::sync::mpsc::Receiver<T>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let f = move || {
        let _ = tx.send(f());
    };
    let spawned = std::thread::Builder::new().name("early".into()).spawn(f);
    spawned.ok().map(|_| rx)
}

fn read_cards() -> Cards {
    use crow_win32::sysinfo;
    (sysinfo::gpus(), sysinfo::cpu().name)
}

/// How long until Explorer may be closed, milliseconds.
fn close_wait() -> u32 {
    let since = crow_win32::session::signed_in_for().unwrap_or(CLOSE_AFTER_SIGN_IN);
    let wait = CLOSE_AFTER_SIGN_IN.saturating_sub(since).as_millis() as u32;
    wait.max(CLOSE_MS)
}

/// Windows is still starting what it starts at the sign-in.
pub(crate) fn just_signed_in() -> bool {
    crow_win32::session::signed_in_for().is_some_and(|d| d < std::time::Duration::from_secs(60))
}

fn debug() -> bool {
    std::env::var_os("CROWSHELL_DEBUG").is_some()
}

/// The tooltip window: a click-through layered overlay drawn by the dock.
struct Tooltip {
    window: Window,
    surface: LayeredSurface,
    visible: bool,
    _class: WindowClass, // declared last: dropped after the window
}

struct Passive;

impl WindowHandler for Passive {
    fn on_message(&mut self, _win: Win, _msg: Msg) -> Option<isize> {
        None
    }
}

impl Tooltip {
    fn create() -> crow_win32::Result<Self> {
        let class = WindowClass::register(TOOLTIP_CLASS)?;
        let opts = WindowOptions {
            title: "CrowShell tooltip".into(),
            kind: WindowKind::Overlay,
            width_dips: 1.0,
            height_dips: 1.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &opts, Box::new(Passive))?;
        let surface = LayeredSurface::new(window.win());
        Ok(Self {
            window,
            surface,
            visible: false,
            _class: class,
        })
    }

    fn hide(&mut self) {
        if self.visible {
            self.window.win().set_visible(false);
            self.visible = false;
        }
    }
}

/// The windows Win+D minimized and the one that was in front, to bring them back on the next
/// Win+D; and those that stayed.
type DesktopShown = (Vec<Hwnd>, Option<Hwnd>, Vec<Hwnd>);

struct App {
    /// Previous (idle, busy) system CPU times, and the GPU counters, for the PC info card.
    pc_prev: Option<(u64, u64)>,
    pc_counters: Option<crow_win32::perflib::PcLoad>,
    /// The graphics card (its temperature); opened with the PC card.
    gpu: Option<gpu::Gpu>,
    /// Its other readings, while the system monitor is open.
    gpu_watch: Option<gpu::Watch>,
    pc_hist: PcHistory,
    monitor: Option<(Window, WindowClass, monitor_panel::Mailbox)>,
    monitor_open: bool,
    quick: Option<(Window, WindowClass, quick_panel::Mailbox)>,
    /// The Alt+Tab window switcher.
    switcher: Option<(Window, WindowClass, switcher::Mailbox)>,
    /// The volume and media pop-up.
    osd: Option<(Window, WindowClass, osd::Mailbox)>,
    /// Docks on the other monitors (setting `dock.all_displays`).
    mirrors: Vec<mirror::Mirror>,
    mirror_class: Option<WindowClass>,
    /// The mirror whose input is being handled (`None`: this dock's own).
    input_from: Option<usize>,
    aero: aero::Aero,
    hide: autohide::AutoHide,
    jump: jump::Jump,
    quick_launch: quick::Quick,
    tricks: tricks::Tricks,
    cascade: cascade::Cascade,
    marks: marks::Marks,
    tray: tray_icons::Tray,
    keynav: keynav::KeyNav,
    shortcuts: shortcuts::Shortcuts,
    /// The window the open menu of keyboards is for.
    language_for: Option<Hwnd>,
    multitask: multitask::Multitask,
    snapping: snapping::Snapping,
    /// Win+D.
    desktop_shown: Option<DesktopShown>,
    /// An app tile pressed, and being dragged once the pointer moved far enough.
    drag: Option<Drag>,
    /// Window rectangles from before a Win+arrow snap, for Win+Down to put them back.
    snap_restore: std::collections::HashMap<Hwnd, PxRect>,
    /// What Win+Down minimized, and when.
    snap_minimized: Option<(Hwnd, std::time::Instant)>,
    /// How far the wheel was turned over the volume that has not counted yet.
    wheel: i32,
    /// Where the hover is shown (`None`: this dock).
    hover_on: Option<usize>,
    /// Fullscreen apps in front on their monitors: the dock there is hidden.
    fullscreen: Vec<(Hwnd, PxRect)>,
    /// Tells when the window in front goes fullscreen or leaves it, where Explorer does not.
    cover_watch: Option<(Hwnd, winevent::CoverWatch)>,
    quick_open: bool,
    quick_closed_at: Option<std::time::Instant>,
    /// Endpoint ids of the outputs listed in quick settings, in order.
    quick_outputs: Vec<String>,
    calendar: Option<(Window, WindowClass, calendar_panel::Mailbox)>,
    calendar_open: bool,
    calendar_closed_at: Option<std::time::Instant>,
    /// Clipboard history (Win+V): the items, shared with its panel.
    clip: clip_panel::Shared,
    /// Reads what is copied, while that is kept.
    clip_reader: Option<crow_win32::clipboard::Reader>,
    clip_panel: Option<(Window, WindowClass, clip_panel::Mailbox)>,
    clip_open: bool,
    taskview: Option<(Window, WindowClass, taskview::Mailbox)>,
    taskview_open: bool,
    snip: Option<(Window, WindowClass, snip::Mailbox)>,
    emoji: Option<(Window, WindowClass, emoji_panel::Mailbox)>,
    emoji_open: bool,
    emoji_closed_at: Option<std::time::Instant>,
    clip_closed_at: Option<std::time::Instant>,
    /// The window in front when the clipboard panel opened: a pick pastes there.
    clip_target: Option<crow_win32::Hwnd>,
    /// When the monitor closed itself (a click on the PC card then must not reopen it).
    monitor_closed_at: Option<std::time::Instant>,
    tray_panel: Option<(Window, WindowClass, tray_panel::Mailbox)>,
    /// The background apps shown in the panel, and the one a menu was opened for.
    tray_apps: Vec<crow_win32::tray::TrayApp>,
    /// Windows hidden in the tray, the last ones in the panel.
    tray_windows: Vec<Hwnd>,
    /// Drives to take out, after those ([`App::ejectable`]).
    tray_drives: Vec<usize>,
    /// The tray host (setting `dock.tray_host`, off by default; ADR-0004).
    tray_host: Option<crow_win32::trayhost::TrayHost>,
    /// The Windows key hook (setting `dock.win_key`).
    win_key: Option<crow_win32::winkey::WinKey>,
    /// Hosted icons shown first in the background apps panel: (id, pid).
    tray_hosted: Vec<(u64, u32)>,
    /// The app whose own tray menu is open over the panel.
    tray_menu_pid: Option<u32>,
    tray_menu_for: Option<String>,
    /// Processes of a background app asked to quit, and their executable: ended when
    /// [`TIMER_TRAY_QUIT`] fires if they are still running.
    tray_quitting: Option<(std::collections::HashSet<u32>, String)>,
    settings: Settings,
    settings_msg: u32,
    /// `--keep-taskbar` forces the stock taskbar to stay, whatever the settings say.
    keep_taskbar: bool,
    preview: Option<(Window, WindowClass, preview::Mailbox)>,
    /// The app whose previews are showing (its key), and whether the cursor is over them.
    preview_for: Option<String>,
    preview_hovered: bool,
    menu: Option<(Window, WindowClass, menu::Mailbox)>,
    /// The app a context menu was opened for (its key).
    menu_for: Option<String>,
    /// The apps in the menu of those there is no room for (`overflow.rs`).
    more_apps: Vec<String>,
    network: Option<crow_win32::network::Watch>,
    media: Option<crow_win32::media::Media>,
    audio: Option<crow_win32::audio::Volume>,
    launcher: Option<(Window, WindowClass)>,
    /// The classic start menu and the Run window, once they were wanted.
    classic: Option<(Window, WindowClass)>,
    run_box: Option<(Window, WindowClass, run_box::Mailbox)>,
    /// The apps (their keys) that were running at the last look.
    running: Option<std::collections::HashSet<String>>,
    hide_taskbar: bool,
    stock: Option<StockTaskbar>,
    hotkey: Option<HotKey>,
    taskbar_created: u32,
    ping: u32,
    /// Icons of apps far away, read on threads.
    far_icons: (
        std::sync::mpsc::Sender<FarIcon>,
        std::sync::mpsc::Receiver<FarIcon>,
    ),
    /// What Explorer's taskbar did, asked of the dock ([`crow_win32::shell::DOCK_DOES`]).
    dock_does: u32,
    /// Settings asks to forget what was copied.
    forget_copies: u32,
    /// Explorer is running; its taskbar window.
    explorer: bool,
    explorer_tray: Option<Hwnd>,
    /// The user asked for Explorer, which is starting.
    calling_explorer: bool,
    /// Windows is about to start Explorer (the dock was started before it).
    awaiting: bool,
    /// They did once: it is not closed again.
    explorer_wanted: bool,
    /// How often an Explorer nobody asked for was closed again.
    closed_again: u32,
    /// Folder windows of Explorer's that are being taken over.
    taken: Vec<Hwnd>,
    /// The hour the desktop's icons were last remembered in, and whether the dock has run
    /// for a minute.
    remembered: Option<u16>,
    settled: bool,
    /// Monitors whose work area the dock sets itself (only when nothing manages appbars).
    own_work: Vec<PxRect>,
    /// Notification banners, where Windows does not show them.
    banner: Option<(Window, WindowClass, banner::Mailbox)>,
    /// Drives and phones that are in, and what is done about new ones.
    plugged: plugged::Plugged,
    /// What the banner of something that did not open offers in its place.
    offered: Offers,
    /// The keys of shortcuts.
    shortcut_keys: shortcut_keys::Keys,
    /// The hour the drives' space was looked at last.
    space_hour: Option<u16>,
    batteries: batteries::Watch,
    /// Who uses the microphone and the camera, while that is shown.
    in_use: Option<in_use::Watch>,
    auto_plan: autoplan::AutoPlan,
    numbers: numbers::Numbers,
    /// Night light's strength now, 0 to 1.
    night: f32,
    /// Whether Night light's hours were on at the last look; `None` before the first.
    night_hours: Option<bool>,
    /// A window being dragged (without Explorer).
    window_drag: Option<drag_snap::Drag>,
    /// Times the dock's band was asked for again.
    band_tries: u32,
    dock: Dock,
    surface: Option<LayeredSurface>,
    tooltip: Option<Tooltip>,
    tip_for: Option<Hit>,
    hooks: Vec<WinEventHook>,
    appbar: Option<AppBar>,
    /// HDR state of each display that reports one, by its top-left corner; read again on
    /// display changes and after the dock's switch is used.
    hdr: Vec<((i32, i32), crow_win32::display::Hdr)>,
    /// Which edge the dock is on, how long and how large it is.
    shape: Shape,
    mon: Option<MonitorRects>,
    band: Option<PxRect>,
    rect: Option<PxRect>,
    glass: Option<Glass>,
    glass_image: Option<(PxRect, Image)>,
    topmost: bool,
    frame_pending: bool,
    /// A frame of only the PC card.
    pc_frame_pending: bool,
    clock_frame_pending: bool,
    tiles_frame_pending: bool,
    /// The dock was not drawn while a fullscreen app hid it.
    stale: bool,
    /// The seconds' timer stopped while no dock could be seen (`docks_back` starts it).
    seconds_resting: bool,
    tracking_leave: bool,
    /// `--measure`: hidden, and nothing outside this process is touched.
    measure: Option<measure::Run>,
    /// What can wait until the dock is seen has been started.
    later: bool,
    /// The volume and the network, read by a thread while the dock is made.
    early: Option<std::sync::mpsc::Receiver<Early>>,
    /// The graphics cards and the processor's name, as well.
    cards: Option<std::sync::mpsc::Receiver<Cards>>,
}

type Cards = (Vec<crow_win32::sysinfo::Gpu>, String);
type Early = (Option<(f32, bool)>, Option<crow_win32::network::Status>);

impl App {
    fn new(hide_taskbar: bool) -> crow_render::Result<Self> {
        let early = aside(|| {
            let _com = crow_win32::com::init_sta();
            (crow_win32::audio::peek(), crow_win32::network::current())
        });
        let settings = Settings::load();
        hide_windows_apps(&settings);
        let cards = settings.pc_info.then(|| aside(read_cards)).flatten();
        let shape = Shape::of(&settings);
        crow_ui::glass::load();
        Ok(Self {
            pc_prev: None,
            pc_counters: None,
            gpu: None,
            gpu_watch: None,
            pc_hist: PcHistory::default(),
            monitor: None,
            monitor_open: false,
            quick: None,
            switcher: None,
            osd: None,
            mirrors: Vec::new(),
            mirror_class: None,
            input_from: None,
            aero: Default::default(),
            hide: Default::default(),
            jump: Default::default(),
            quick_launch: Default::default(),
            tricks: Default::default(),
            cascade: Default::default(),
            marks: Default::default(),
            tray: Default::default(),
            keynav: Default::default(),
            shortcuts: Default::default(),
            language_for: None,
            multitask: Default::default(),
            snapping: Default::default(),
            desktop_shown: None,
            drag: None,
            snap_restore: std::collections::HashMap::new(),
            snap_minimized: None,
            wheel: 0,
            hover_on: None,
            fullscreen: Vec::new(),
            cover_watch: None,
            quick_open: false,
            quick_closed_at: None,
            quick_outputs: Vec::new(),
            calendar: None,
            calendar_open: false,
            calendar_closed_at: None,
            clip: std::rc::Rc::new(std::cell::RefCell::new(load_clip_history())),
            clip_reader: None,
            clip_panel: None,
            clip_open: false,
            taskview: None,
            taskview_open: false,
            snip: None,
            emoji: None,
            emoji_open: false,
            emoji_closed_at: None,
            clip_closed_at: None,
            clip_target: None,
            monitor_closed_at: None,
            tray_panel: None,
            tray_apps: Vec::new(),
            tray_windows: Vec::new(),
            tray_drives: Vec::new(),
            tray_host: None,
            win_key: None,
            tray_hosted: Vec::new(),
            tray_menu_pid: None,
            tray_menu_for: None,
            tray_quitting: None,
            hide_taskbar: hide_taskbar && settings.replace_taskbar,
            keep_taskbar: !hide_taskbar,
            settings,
            settings_msg: msg::register(crow_config::CHANGED_MESSAGE),
            preview: None,
            preview_for: None,
            preview_hovered: false,
            menu: None,
            menu_for: None,
            more_apps: Vec::new(),
            network: None,
            media: None,
            audio: None,
            launcher: None,
            classic: None,
            run_box: None,
            running: None,
            stock: None,
            hotkey: None,
            taskbar_created: crow_win32::taskbar::taskbar_created_message(),
            ping: msg::register(PING),
            far_icons: std::sync::mpsc::channel(),
            dock_does: msg::register(crow_win32::shell::DOCK_DOES),
            forget_copies: msg::register(crow_config::FORGET_COPIES_MESSAGE),
            explorer: true,
            explorer_tray: None,
            calling_explorer: false,
            awaiting: false,
            explorer_wanted: false,
            closed_again: 0,
            taken: Vec::new(),
            remembered: None,
            settled: false,
            own_work: Vec::new(),
            banner: None,
            plugged: Default::default(),
            offered: Offers::default(),
            shortcut_keys: Default::default(),
            space_hour: None,
            batteries: Default::default(),
            in_use: None,
            auto_plan: Default::default(),
            numbers: Default::default(),
            night: 0.0,
            night_hours: None,
            window_drag: None,
            band_tries: 0,
            dock: Dock::new()?,
            surface: None,
            tooltip: None,
            tip_for: None,
            hooks: Vec::new(),
            appbar: None,
            hdr: Vec::new(),
            shape,
            mon: None,
            band: None,
            rect: None,
            glass: None,
            glass_image: None,
            topmost: true,
            frame_pending: false,
            pc_frame_pending: false,
            clock_frame_pending: false,
            tiles_frame_pending: false,
            stale: false,
            seconds_resting: false,
            tracking_leave: false,
            measure: None,
            later: false,
            early,
            cards,
        })
    }

    /// Takes the volume and the network, if they have been read (it nearly always is): so that the first
    /// frame shows it.
    fn hear_early(&mut self) {
        let Some(rx) = self.early.take() else { return };
        if let Ok((volume, network)) = rx.recv_timeout(std::time::Duration::from_millis(15)) {
            self.dock.volume = volume;
            self.dock.network = network;
        }
    }

    /// The dots per inch the dock is drawn at: the display's, more for a larger dock.
    fn d(&self, win: Win) -> u32 {
        let w = match self.input_from {
            Some(i) => self.mirrors.get(i).map_or(win, |m| m.window.win()),
            None => win,
        };
        self.shape.dpi(w.dpi())
    }

    /// Where what belongs to a part of the dock opens.
    fn spot(&self, win: Win, part: Rect) -> Option<Spot> {
        Some(self.shape.spot(self.rect?, part, self.d(win)))
    }

    /// Where a part of the dock's layout is (a tile that is not shown: nowhere).
    fn spot_of(&self, win: Win, hit: Hit) -> Option<Spot> {
        self.spot(win, self.layout(win).rect_of(hit)?)
    }

    /// Where what belongs to no part opens: the middle of the dock.
    fn middle(&self, win: Win) -> Option<Spot> {
        let (w, h) = self.layout(win).size();
        self.spot(win, Rect::new(0.0, 0.0, w, h))
    }

    /// Regroups the apps and loads the icons of new ones.
    fn refresh_apps(&mut self, win: Win) {
        let room = self
            .band
            .map(|b| (self.shape.room(b, self.d(win)), self.hdr_on(self.mon)));
        self.dock.refresh_apps(self.d(win), room);
        // Of a share that is gone Windows says nothing for 20 s: not here.
        let px = self.dock.icon_px();
        for (key, path) in std::mem::take(&mut self.dock.far_wanted) {
            let tx = self.far_icons.0.clone();
            let spawned = std::thread::Builder::new()
                .name("dock-icon".into())
                .spawn(move || {
                    let _com = crow_win32::com::init_sta();
                    let b = crow_win32::files::icon(&path, px);
                    if tx.send((key, b, px)).is_ok() {
                        win.post(FAR_ICON, 0, 0);
                    }
                });
            if let Err(e) = spawned {
                eprintln!("an icon isn't read: {e}");
            }
        }
        self.count_starts();
        if !self.settings.power.apps.is_empty() {
            self.check_plan();
        }
    }

    /// Counts the programs that were started since the last look, for the list of the classic
    /// start menu.
    fn count_starts(&mut self) {
        if !self.settings.classic_start || self.measure.is_some() {
            self.running = None;
            return;
        }
        let apps = self.dock.apps.items.iter();
        let now: Vec<(&str, Option<&str>)> = apps
            .filter(|a| !a.windows.is_empty())
            .map(|a| (a.key.as_str(), a.path.as_deref()))
            .collect();
        if let Some(before) = &self.running {
            for (_, path) in now.iter().filter(|(k, _)| !before.contains(*k)) {
                if let Some(p) = path {
                    programs::Usage::count(p);
                }
            }
        }
        self.running = Some(now.into_iter().map(|(k, _)| k.to_string()).collect());
    }

    /// Schedules one frame; many changes in one batch draw once.
    fn request_frame(&mut self, win: Win) {
        if !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    /// Schedules a frame that only draws the PC card again: what changes every two seconds.
    fn request_pc_frame(&mut self, win: Win) {
        if !self.frame_pending && !self.pc_frame_pending {
            self.pc_frame_pending = true;
            win.post(FRAME, 1, 0);
        }
    }

    fn on_create(&mut self, win: Win) {
        self.surface = Some(LayeredSurface::new(win));
        if self.hide_taskbar {
            // Before the appbar registers, so its first position already sees the space the
            // auto-hiding taskbar gave back.
            match StockTaskbar::hide() {
                Ok(s) => self.stock = Some(s),
                Err(e) => eprintln!("stock taskbar left as it is: {e}"),
            }
        }
        let restore = Mods {
            ctrl: true,
            alt: true,
            shift: true,
            win: false,
        };
        if self.measure.is_none() {
            match HotKey::register(win, HOTKEY_RESTORE, restore, b'R' as u32) {
                Ok(h) => self.hotkey = Some(h),
                Err(e) => eprintln!("Ctrl+Alt+Shift+R unavailable: {e}"),
            }
            self.register_appbar(win);
        }
        if self.measure.is_some() {
            self.explorer = false; // Explorer's and CrowShell's desktops are left alone
        } else {
            self.look_for_explorer();
        }
        winevent::set_notify(win, NOTIFY_WINEVENTS);
        // Narrow ranges; LOCATIONCHANGE (0x800B) stays outside all of them.
        let ranges = [
            (
                winevent::EVENT_SYSTEM_FOREGROUND,
                winevent::EVENT_SYSTEM_FOREGROUND,
            ),
            (
                winevent::EVENT_SYSTEM_MENUPOPUPEND,
                winevent::EVENT_SYSTEM_MENUPOPUPEND,
            ),
            (
                winevent::EVENT_SYSTEM_MINIMIZESTART,
                winevent::EVENT_SYSTEM_MINIMIZEEND,
            ),
            (
                winevent::EVENT_SYSTEM_MOVESIZESTART,
                winevent::EVENT_SYSTEM_MOVESIZEEND,
            ),
            (winevent::EVENT_OBJECT_CREATE, winevent::EVENT_OBJECT_HIDE),
            (
                winevent::EVENT_OBJECT_NAMECHANGE,
                winevent::EVENT_OBJECT_NAMECHANGE,
            ),
            (
                winevent::EVENT_OBJECT_CLOAKED,
                winevent::EVENT_OBJECT_UNCLOAKED,
            ),
        ];
        for (min, max) in ranges {
            match WinEventHook::install(min, max) {
                Ok(h) => self.hooks.push(h),
                Err(e) => eprintln!("WinEvent hook {min:#x}-{max:#x} failed: {e}"),
            }
        }
        trace::mark("hooks");
        self.apply_look();
        self.dock.apps.pins = pins::load();
        self.dock.list.resync();
        self.dock.list.foreground = crow_win32::hwnd::foreground();
        if let Some(fg) = self.dock.list.foreground {
            self.dock.apps.touch(fg);
        }
        trace::mark("window list");
        self.refresh_apps(win);
        trace::mark("apps");
        self.update_clock(win);
        self.apply_seconds(win);
        self.apply_pc_info(win);
        trace::mark("pc info");
        self.apply_bar(win);
        self.refresh_language(win, false);
        if let Some(m) = &mut self.measure {
            m.begin(win);
        }
        trace::mark("made");
        win.post(RELAYOUT, 0, 0);
        // Should it not be drawn (a fullscreen app hides it).
        win.set_timer(TIMER_LATER, LATER_MS);
    }

    /// What can wait until the dock is seen, a part at a time: `step` is the next one.
    fn start_later(&mut self, win: Win, step: usize) {
        match step {
            0 => {
                if std::mem::replace(&mut self.later, true) {
                    return;
                }
                win.kill_timer(TIMER_LATER);
                crow_win32::signal::Signal::raise_named(SHOWN);
                if self.measure.is_none() {
                    start_usb_screens();
                    self.start_acting(win);
                }
            }
            1 => self.start_sounds(win),
            2 => self.create_panels(win),
            3 => {
                trace::mark("panels");
                self.create_launcher(win);
                trace::mark("launcher");
                self.accept_drops(win);
                if self.measure.is_none() {
                    // Not before there is a launcher for it to open.
                    self.apply_win_key(win);
                    self.start_workers(win);
                    self.check_wallpaper(win, false);
                    use crow_win32::procs::{Priority, set_priority};
                    let _ = set_priority(std::process::id(), Priority::Normal);
                }
                self.dock.keep_icons();
                trace::mark("settled");
                return;
            }
            _ => return,
        }
        win.post(LATER, step + 1, 0);
    }

    /// Everything that changes something outside of this process.
    fn start_acting(&mut self, win: Win) {
        self.apply_tray_host(win);
        self.apply_marks(win);
        self.apply_shortcuts(win);
        tricks::clean_up();
        multitask::rescue();
        self.apply_tricks(win);
        self.apply_multitask(win);
        self.apply_snapping(win);
        self.apply_desktop();
        self.correct_colors();
        self.check_night(win);
        self.start_plans();
        if self.awaiting {
            win.set_timer(TIMER_AWAIT, AWAIT_MS);
        }
        if self.explorer && self.settings.without_explorer {
            win.set_timer(TIMER_CLOSE, close_wait());
        }
    }

    /// The programs that run beside the dock.
    fn start_workers(&mut self, win: Win) {
        // The PC's RGB lights, as the user set them in Settings: a process of its own.
        if crow_lighting::worker::wanted()
            && let Some(exe) = companion_path("crowshell-settings.exe")
            && let Err(e) = crow_lighting::worker::start(&exe)
        {
            eprintln!("lighting not started: {e}");
        }
        // The fans, as well: when one is to be kept at a speed or a curve, or one was left at
        // a speed by a process that died.
        start_fans(crow_fans::worker::needed);
        // The color filter, when it was left on.
        if crow_config::magnifier::Magnifier::load().filter_on
            && !crow_win32::magnify::tell(crow_win32::magnify::Command::Reload)
            && let Some(exe) = companion_path("crowshell-magnifier.exe")
            && let Err(e) = crow_win32::shell::run(&exe, "--colors")
        {
            eprintln!("color filter not started: {e}");
        }
        self.arm_wallpaper(win);
        win.set_timer(TIMER_GADGETS, GADGETS_MS);
        self.follow_pins(win);
    }

    /// Finds the pinned programs that an update moved to another folder.
    fn follow_pins(&self, win: Win) {
        let mut pins = self.dock.apps.pins.clone();
        let look = move || {
            let _com = crow_win32::com::init_sta();
            let before = pins.clone();
            // Not over what was pinned meanwhile.
            if pins::follow(&mut pins) && pins::load() == before {
                pins::save(&pins);
                win.post(PINS_CHANGED, 0, 0);
            }
        };
        if let Err(e) = std::thread::Builder::new().name("pins".into()).spawn(look) {
            eprintln!("pins: {e}");
        }
    }

    /// The volume, what plays, the network.
    fn start_sounds(&mut self, win: Win) {
        match crow_win32::audio::Volume::open(win, NOTIFY_AUDIO) {
            Ok(v) => {
                self.dock.volume = v.get();
                self.audio = Some(v);
            }
            Err(e) => eprintln!("volume unavailable: {e}"),
        }
        trace::mark("audio");
        self.media = Some(crow_win32::media::Media::start(win, NOTIFY_MEDIA));
        trace::mark("media");
        self.dock.network = crow_win32::network::current();
        match crow_win32::network::Watch::start(win, NOTIFY_NETWORK) {
            Ok(w) => self.network = Some(w),
            Err(e) => eprintln!("network status changes unavailable: {e}"),
        }
        if just_signed_in() {
            win.set_timer(TIMER_SERVICES, SERVICES_MS);
        }
        self.request_frame(win);
    }

    /// What Windows had no answer about so soon after the sign-in.
    fn ask_services_again(&mut self, win: Win) {
        match &mut self.audio {
            Some(a) if a.get().is_none() => a.rebind(),
            Some(_) => {}
            none => *none = crow_win32::audio::Volume::open(win, NOTIFY_AUDIO).ok(),
        }
        self.dock.volume = self.audio.as_ref().and_then(|a| a.get());
        if self.network.is_none() {
            self.network = crow_win32::network::Watch::start(win, NOTIFY_NETWORK).ok();
        }
        self.dock.network = crow_win32::network::current();
        self.request_frame(win);
    }

    fn create_panels(&mut self, win: Win) {
        match create_panel(QUICK_CLASS, "CrowShell quick settings", |mb| {
            quick_panel::Panel::new(mb)
        }) {
            Ok(p) => self.quick = Some(p),
            Err(e) => eprintln!("quick settings unavailable: {e}"),
        }
        match create_panel(CALENDAR_CLASS, "CrowShell calendar", |mb| {
            calendar_panel::Panel::new(mb, Some(win))
        }) {
            Ok(p) => self.calendar = Some(p),
            Err(e) => eprintln!("calendar unavailable: {e}"),
        }
        self.clip
            .borrow_mut()
            .keep(match self.settings.clip_history {
                true => self.settings.clip_most as usize,
                false => 0,
            });
        let shared = self.clip.clone();
        match create_panel(CLIP_CLASS, "CrowShell clipboard", |mb| {
            clip_panel::Panel::new(mb, shared)
        }) {
            Ok(p) => self.clip_panel = Some(p),
            Err(e) => eprintln!("clipboard history unavailable: {e}"),
        }
        match create_panel(
            TASKVIEW_CLASS,
            "CrowShell task view",
            taskview::TaskView::new,
        ) {
            Ok(p) => self.taskview = Some(p),
            Err(e) => eprintln!("task view unavailable: {e}"),
        }
        match create_snip() {
            Ok(p) => self.snip = Some(p),
            Err(e) => eprintln!("screenshot tool unavailable: {e}"),
        }
        match create_panel(EMOJI_CLASS, "CrowShell emoji", emoji_panel::Panel::new) {
            Ok(p) => self.emoji = Some(p),
            Err(e) => eprintln!("emoji picker unavailable: {e}"),
        }
        if self.measure.is_none()
            && let Err(e) = crow_win32::clipboard::listen(win)
        {
            eprintln!("clipboard history not listening: {e}");
        }
        match create_osd() {
            Ok(p) => self.osd = Some(p),
            Err(e) => eprintln!("volume pop-up unavailable: {e}"),
        }
        match create_switcher() {
            Ok(p) => self.switcher = Some(p),
            Err(e) => eprintln!("window switcher unavailable: {e}"),
        }
        match create_monitor() {
            Ok(p) => self.monitor = Some(p),
            Err(e) => eprintln!("system monitor unavailable: {e}"),
        }
        match create_tray_panel() {
            Ok(p) => self.tray_panel = Some(p),
            Err(e) => eprintln!("background apps panel unavailable: {e}"),
        }
        match create_preview() {
            Ok(p) => self.preview = Some(p),
            Err(e) => eprintln!("window previews unavailable: {e}"),
        }
        match create_menu() {
            Ok(m) => self.menu = Some(m),
            Err(e) => eprintln!("context menus unavailable: {e}"),
        }
    }

    fn create_launcher(&mut self, win: Win) {
        match create_launcher(win.dpi()) {
            Ok(l) => self.launcher = Some(l),
            Err(e) => eprintln!("launcher unavailable: {e}"),
        }
        match Tooltip::create() {
            Ok(t) => self.tooltip = Some(t),
            Err(e) => eprintln!("tooltips unavailable: {e}"),
        }
    }

    /// Gives the displays the colors the user calibrated (Settings > Display).
    fn correct_colors(&self) {
        let colors = crow_ui::screens::colors(&self.settings);
        if self.measure.is_none() && crow_win32::nightlight::correct(colors) {
            crow_win32::nightlight::set(self.night);
        }
    }

    /// Turns Night light on or off at the hours set for it, and fades to the strength it
    /// should have now.
    fn check_night(&mut self, win: Win) {
        if self.measure.is_some() {
            return;
        }
        if let Some(crow_config::NightSchedule(span)) = self.settings.night_schedule {
            let t = crow_win32::clock::now();
            let inside = crow_win32::nightlight::in_span(t.hour() * 60 + t.minute(), span);
            // Only when the hours begin or end: in between, the user's own switch counts.
            if self.night_hours != Some(inside) {
                self.night_hours = Some(inside);
                if self.settings.night_on != inside {
                    self.set_night(inside);
                }
            }
        } else {
            self.night_hours = None;
        }
        if (self.night - self.night_target()).abs() > f32::EPSILON {
            win.set_timer(TIMER_NIGHT, NIGHT_STEP_MS);
        }
    }

    fn night_target(&self) -> f32 {
        if self.settings.night_on {
            f32::from(self.settings.night_warmth) / 100.0
        } else {
            0.0
        }
    }

    /// Switches Night light and keeps it in the settings file.
    fn set_night(&mut self, on: bool) {
        self.settings = Settings::load();
        hide_windows_apps(&self.settings);
        self.settings.night_on = on;
        if let Err(e) = self.settings.save() {
            eprintln!("settings not saved: {e}");
        }
    }

    /// One step of the fade.
    fn fade_night(&mut self, win: Win) {
        let to = self.night_target();
        let step = (to - self.night).clamp(-0.05, 0.05);
        self.night = if (to - self.night).abs() <= 0.05 {
            to
        } else {
            self.night + step
        };
        let (done, of) = crow_win32::nightlight::set(self.night);
        if self.night == to {
            win.kill_timer(TIMER_NIGHT);
            if done < of {
                eprintln!("night light: {done} of {of} displays took it");
            }
        }
    }

    /// A window's drag began or ended (hooked only without Explorer).
    fn follow_window_drag(&mut self, win: Win, events: &[winevent::WinEvent]) {
        for e in events {
            match e.event {
                // Dragging windows to the screen's edges is Explorer's while it runs.
                winevent::EVENT_SYSTEM_MOVESIZESTART
                    if !self.explorer
                        && self.dock.list.entries.iter().any(|w| w.hwnd == e.hwnd) =>
                {
                    self.window_drag = Some(drag_snap::Drag::begin(e.hwnd, self.drag_ways()));
                    win.set_timer(TIMER_DRAG, DRAG_STEP_MS);
                }
                winevent::EVENT_SYSTEM_MOVESIZEEND => {
                    win.kill_timer(TIMER_DRAG);
                    let drag = self.window_drag.take();
                    if let Some(old) = drag.as_ref().and_then(|d| d.resized_from()) {
                        self.resized(e.hwnd, old);
                    }
                    let moved = drag.as_ref().and_then(|d| d.moved_from());
                    let before = drag.as_ref().and_then(|d| d.before());
                    let was_put = moved.is_some_and(|at| self.was_put_at(e.hwnd, at));
                    let end = drag.and_then(|d| d.end());
                    if was_put && end.is_none() {
                        self.let_go(e.hwnd, moved);
                    }
                    self.note_places();
                    let Some((h, zone, work, rest)) = end else {
                        continue;
                    };
                    if zone == drag_snap::Zone::Full {
                        h.maximize();
                    } else if let Some(now) = h.rect() {
                        let frame = crow_win32::dwm::frame_bounds(h).unwrap_or(now);
                        // Where it was before the drag; or, if it had been put there, what
                        // is known of before that.
                        if !was_put || !self.snap_restore.contains_key(&h) {
                            self.snap_restore.insert(h, before.unwrap_or(now));
                        }
                        h.move_to(snap::outer(zone.rect(work), now, frame));
                        self.snapped_to(h, zone, work, rest);
                    }
                }
                _ => {}
            }
        }
    }

    fn register_appbar(&mut self, win: Win) {
        self.appbar = None; // unregister first (no-op after an Explorer restart)
        if self.hides() {
            return; // takes no room
        }
        match AppBar::register(win, NOTIFY_APPBAR) {
            Ok(ab) => self.appbar = Some(ab),
            Err(e) => eprintln!("appbar registration failed, not reserving screen space: {e}"),
        }
    }

    /// Opens or closes what the Start tile and the Windows key open: the launcher, or the
    /// classic start menu.
    fn toggle_start(&mut self, win: Win) {
        if !self.settings.classic_start {
            return self.toggle_launcher(win);
        }
        self.reveal(win, self.input_from.map_or(0, |i| i + 1));
        if self.classic.is_none() {
            match create_classic(win) {
                Ok(c) => self.classic = Some(c),
                Err(e) => eprintln!("the classic start menu is unavailable: {e}"),
            }
        }
        match (&self.classic, self.spot_of(win, Hit::Start)) {
            (Some((w, _)), Some(spot)) => {
                let (wparam, lparam) = launcher::spot_params(spot);
                w.win().post(classic::TOGGLE, wparam, lparam);
            }
            _ => self.toggle_launcher(win),
        }
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Opens the Run window, or closes it.
    fn toggle_run(&mut self, win: Win) {
        if !self.settings.run_box {
            return self.toggle_launcher(win);
        }
        if self.run_box.is_none() {
            let make = |mb| run_box::RunBox::new(mb, Some(win));
            match create_panel(RUN_CLASS, "Run", make) {
                Ok(r) => self.run_box = Some(r),
                Err(e) => eprintln!("the Run window is unavailable: {e}"),
            }
        }
        match (&self.run_box, self.spot_of(win, Hit::Start)) {
            (Some((w, _, mailbox)), Some(spot)) => {
                *mailbox.borrow_mut() = Some(spot);
                w.win().post(run_box::SHOW, 0, 0);
            }
            _ => self.toggle_launcher(win),
        }
    }

    /// Opens or closes the launcher above the bar. Without a launcher (creation failed), the
    /// Start tile opens the Windows Start menu (`DefWindowProc` handles `SC_TASKLIST`).
    fn toggle_launcher(&mut self, win: Win) {
        self.reveal(win, self.input_from.map_or(0, |i| i + 1));
        match (&self.launcher, self.middle(win)) {
            (Some((w, _)), Some(spot)) => {
                let (wparam, lparam) = launcher::spot_params(spot);
                w.win().post(launcher::TOGGLE, wparam, lparam);
            }
            _ => win.post(WM_SYSCOMMAND, SC_TASKLIST, 0),
        }
    }

    /// While an app's own tray menu is open over the panel: close the panel when the menu
    /// closes (a standard menu) or when another app comes to the front (custom menus such as
    /// Steam's have no menu events).
    fn follow_tray_menu(&mut self, events: &[winevent::WinEvent]) {
        let Some(pid) = self.tray_menu_pid else {
            return;
        };
        let me = std::process::id();
        let done = events.iter().any(|e| match e.event {
            winevent::EVENT_SYSTEM_MENUPOPUPEND => true,
            winevent::EVENT_SYSTEM_FOREGROUND => {
                e.hwnd.process_id().is_some_and(|p| p != pid && p != me)
            }
            _ => false,
        });
        if done {
            self.tray_menu_pid = None;
            if let Some((w, _, _)) = &self.tray_panel {
                w.win().post(tray_panel::HIDE, 0, 0);
            }
        }
    }

    /// Starts or stops the Windows key hook to match the setting (only with a launcher to open).
    /// It also runs, but leaves every key to Windows, where only games have the key off.
    fn apply_win_key(&mut self, win: Win) {
        let s = &self.settings;
        let want = (s.win_key || s.win_off_in_games) && self.launcher.is_some();
        crow_win32::winkey::set_print_screen(self.settings.print_screen);
        crow_win32::winkey::set_off_in_games(self.settings.win_off_in_games);
        crow_win32::winkey::set_color_picker(self.settings.color_picker);
        crow_win32::winkey::set_terminal(crow_config::terminal::Terminal::load().quake);
        match (&self.win_key, want) {
            (None, true) => match crow_win32::winkey::WinKey::start(win, NOTIFY_WINKEY) {
                Ok(k) => {
                    let front = crow_win32::hwnd::foreground();
                    let full = front.filter(|h| monitor::fullscreen_monitor(*h).is_some());
                    k.set_fullscreen(full.is_some_and(shortcuts::may_be_game));
                    self.win_key = Some(k);
                }
                Err(e) => eprintln!("Windows key hook not installed: {e}"),
            },
            (Some(_), false) => self.win_key = None,
            _ => {}
        }
        if let Some(k) = &self.win_key {
            k.set_enabled(self.settings.win_key);
        }
    }

    /// Starts or stops the tray host to match the setting.
    fn apply_tray_host(&mut self, win: Win) {
        if self.awaiting {
            return; // Explorer makes its own first
        }
        if self.settings.tray_host && self.tray_host.is_none() {
            match crow_win32::trayhost::TrayHost::start(Some((win, NOTIFY_TRAY))) {
                Ok(h) => self.tray_host = Some(h),
                Err(e) => eprintln!("tray host not started: {e}"),
            }
            self.update_tray_geometry(win);
        } else if !self.settings.tray_host && self.tray_host.is_some() {
            self.tray_host = None; // hands the icons back to Explorer
            self.tray_hosted.clear();
        }
    }

    /// A message an app shows at its tray icon, as a banner. Windows' own cannot show it, with
    /// or without Explorer: the icon is here.
    fn show_balloon(&mut self, win: Win) {
        let Some(b) = self.tray_host.as_ref().and_then(|h| h.take_balloon()) else {
            return;
        };
        let app = crow_win32::process::image_path(b.pid)
            .ok()
            .and_then(|exe| crow_win32::process::file_description(&exe))
            .unwrap_or_else(|| "App".into());
        let image = self
            .tray_host
            .as_ref()
            .and_then(|h| h.with_icon(b.id, |i| self.dock.renderer.image_from_icon(i).ok()))
            .flatten();
        // Windows keeps no list of these: the calendar does.
        let copy = self
            .tray_host
            .as_ref()
            .and_then(|h| h.with_icon(b.id, |i| self.dock.renderer.image_from_icon(i).ok()))
            .flatten();
        if let Some((w, _, _)) = &self.calendar {
            calendar_panel::keep(calendar_panel::Kept {
                app: app.clone(),
                image: copy,
                title: b.title.clone(),
                text: b.text.clone(),
                program: crow_win32::process::image_path(b.pid).ok(),
            });
            w.win().post(calendar_panel::KEPT_ONE, 0, 0);
        }
        self.show_banner(banner::Balloon {
            icon: b.id,
            app,
            image,
            title: b.title,
            text: b.text,
            reply_to: win,
        });
    }

    /// An app fills the screen: it is in front, or on the display that banners are on. A film
    /// on another one leaves them alone.
    fn filled(&self) -> bool {
        let banners_on = monitor::primary().map(|m| m.monitor);
        let front = self.dock.list.foreground;
        let mut all = self.fullscreen.iter();
        all.any(|(h, r)| Some(*h) == front || Some(*r) == banners_on)
    }

    /// The window in front fills its display: a game, a film.
    pub(crate) fn full_in_front(&self) -> bool {
        let front = crow_win32::hwnd::foreground();
        self.fullscreen.iter().any(|(h, _)| Some(*h) == front)
    }

    /// Shows a message as a banner, unless something fills the screen; whether it did.
    pub(crate) fn show_banner(&mut self, b: banner::Balloon) -> bool {
        if self.settings.quiet_fullscreen && self.filled() {
            return false; // as Windows does
        }
        if self.banner.is_none() {
            self.banner = create_banner()
                .inspect_err(|e| eprintln!("notification banners unavailable: {e}"))
                .ok();
        }
        let Some((w, _, mailbox)) = &self.banner else {
            return false;
        };
        *mailbox.borrow_mut() = Some(b);
        w.win().post(banner::BALLOON, 0, 0);
        true
    }

    /// Tells the tray host where the dock and its background-apps button are.
    fn update_tray_geometry(&mut self, win: Win) {
        let (Some(host), Some(rect)) = (&self.tray_host, self.rect) else {
            return;
        };
        let l = self.layout(win);
        let tray = l.rect_of(Hit::Tray).unwrap_or(l.tray);
        let anchor = self.shape.on_screen(rect, tray, self.d(win));
        host.set_geometry(rect, anchor);
    }

    fn open_tray_panel(&mut self, win: Win) {
        self.update_tray_geometry(win);
        let (Some((w, _, mailbox)), Some(spot)) = (&self.tray_panel, self.spot_of(win, Hit::Tray))
        else {
            return;
        };
        let px = dpi::to_px(32.0, win.dpi()).max(16) as u32;
        // Hosted icons first (real icons, tooltips and menus), then recorded tray apps that
        // have not sent an icon to the host (Open and Quit only).
        let mut apps = Vec::new();
        let mut hosted_exes = std::collections::HashSet::new();
        self.tray_hosted.clear();
        if let Some(host) = &self.tray_host {
            for icon in host.icons() {
                let exe = crow_win32::process::image_path(icon.pid).ok();
                let name = tray_icons::name_of(&icon.tip, exe.as_deref());
                let on_dock = self.on_dock_icon(exe.as_deref());
                if let Some(e) = exe {
                    hosted_exes.insert(e.to_lowercase());
                }
                if on_dock {
                    continue;
                }
                apps.push(tray_panel::App {
                    name: dock::utf16(&name),
                    icon: host
                        .with_icon(icon.id, |i| self.dock.renderer.image_from_icon(i).ok())
                        .flatten(),
                });
                self.tray_hosted.push((icon.id, icon.pid));
            }
        }
        self.tray_apps = crow_win32::tray::running()
            .into_iter()
            .filter(|a| !hosted_exes.contains(&a.exe.to_lowercase()))
            .collect();
        apps.extend(self.tray_apps.iter().map(|a| {
            tray_panel::App {
                name: dock::utf16(&tray_name(a)),
                icon: crow_win32::icon::file_icon_sized(&a.exe, px)
                    .and_then(|i| self.dock.renderer.image_from_icon(&i).ok()),
            }
        }));
        // Windows the user hid there.
        self.tray_windows = self.tricks.hidden();
        apps.extend(self.tray_windows.iter().map(|h| {
            let exe = h
                .process_id()
                .and_then(|p| crow_win32::process::image_path(p).ok());
            tray_panel::App {
                name: dock::utf16(&h.title()),
                icon: exe
                    .and_then(|e| crow_win32::icon::file_icon_sized(&e, px))
                    .and_then(|i| self.dock.renderer.image_from_icon(&i).ok()),
            }
        }));
        let drives = self.ejectable();
        apps.extend(drives.iter().map(|(_, name)| {
            tray_panel::App {
                name: dock::utf16(name),
                icon: crow_win32::icon::file_icon_sized("hotplug.dll", px)
                    .and_then(|i| self.dock.renderer.image_from_icon(&i).ok()),
            }
        }));
        self.tray_drives = drives.into_iter().map(|d| d.0).collect();
        *mailbox.borrow_mut() = Some(tray_panel::Request {
            apps,
            spot,
            reply_to: win,
            hosted: self.tray_hosted.len(),
        });
        w.win().post(tray_panel::SHOW, 0, 0);
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Brings a background app forward: its main window if it has one (shown again if hidden),
    /// otherwise start its executable again (tray apps are single-instance and then show their
    /// window).
    fn open_tray_app(&self, app: &crow_win32::tray::TrayApp) {
        let pids = pids_of(&app.exe);
        let windows: Vec<Hwnd> = crow_win32::toplevel::enumerate()
            .into_iter()
            .filter(|h| h.process_id().is_some_and(|p| pids.contains(&p)))
            .collect();
        let visible = windows.iter().find(|h| {
            crow_win32::toplevel::eligibility(**h) == crow_win32::toplevel::Eligibility::Listed
        });
        let hidden = windows
            .iter()
            .find(|h| !h.is_visible() && h.has_caption() && !h.title().is_empty());
        match (visible, hidden) {
            (Some(h), _) => {
                h.activate();
            }
            (None, Some(h)) => {
                h.show_restored();
                h.activate();
            }
            (None, None) => {
                if let Err(e) = crate::opening::open(&app.exe) {
                    failed(&app.exe, &e);
                }
            }
        }
    }

    /// Quits a background app: asks first by closing all its windows (hidden ones too), then
    /// ends whatever is still running after [`TRAY_QUIT_MS`]. Tray apps usually treat a
    /// closed window as "hide to the tray", so asking alone rarely quits them.
    fn quit_tray_app(&mut self, win: Win, app: &crow_win32::tray::TrayApp) {
        let pids = pids_of(&app.exe);
        if pids.is_empty() {
            return;
        }
        for h in crow_win32::toplevel::enumerate() {
            if h.process_id().is_some_and(|p| pids.contains(&p)) {
                h.post(WM_CLOSE, 0, 0);
            }
        }
        self.tray_quitting = Some((pids, app.exe.clone()));
        win.kill_timer(TIMER_TRAY_QUIT);
        win.set_timer(TIMER_TRAY_QUIT, TRAY_QUIT_MS);
    }

    /// Ends the processes of an app asked to quit that are still running (same executable,
    /// so a reused PID is never hit).
    fn finish_tray_quit(&mut self) {
        let Some((pids, exe)) = self.tray_quitting.take() else {
            return;
        };
        for pid in pids_of(&exe).intersection(&pids) {
            if let Err(e) = crow_win32::procs::terminate(*pid) {
                eprintln!("could not end {exe} (PID {pid}): {e}");
            }
        }
    }

    fn on_tray_pick(&mut self, win: Win, i: usize, how: isize) {
        let click = tray_panel::click_of(how);
        let right = matches!(click, Click::Right | Click::Menu);
        if let Some(&(id, pid)) = self.tray_hosted.get(i) {
            if let Some(h) = &self.tray_host {
                // From the keyboard, what opens goes where the panel is.
                let at = matches!(click, Click::Enter | Click::Menu)
                    .then(|| self.spot_of(win, Hit::Tray).map(|s| s.at))
                    .flatten();
                h.click(id, click, at);
            }
            self.tray_menu_pid = right.then_some(pid);
            return;
        }
        if !right && !matches!(click, Click::Left | Click::Enter) {
            return;
        }
        let i = i - self.tray_hosted.len();
        if let Some(h) = i
            .checked_sub(self.tray_apps.len())
            .and_then(|w| self.tray_windows.get(w).copied())
        {
            self.bring_back(h);
            if let Some((w, _, _)) = &self.tray_panel {
                w.win().post(tray_panel::HIDE, 0, 0);
            }
            return;
        }
        if let Some(drive) = i
            .checked_sub(self.tray_apps.len() + self.tray_windows.len())
            .and_then(|d| self.tray_drives.get(d).copied())
            .filter(|_| !right)
        {
            self.eject_pick(win, drive);
            if let Some((w, _, _)) = &self.tray_panel {
                w.win().post(tray_panel::HIDE, 0, 0);
            }
            return;
        }
        let Some(app) = self.tray_apps.get(i).cloned() else {
            return;
        };
        if !right {
            self.open_tray_app(&app);
            return;
        }
        use menu::Entry::*;
        let entries = vec![
            Header(tray_name(&app)),
            Item {
                id: MI_TRAY_OPEN,
                glyph: '\u{E8A7}',
                label: "Open".into(),
                danger: false,
            },
            Separator,
            Item {
                id: MI_TRAY_QUIT,
                glyph: '\u{E711}',
                label: "Quit".into(),
                danger: true,
            },
        ];
        self.tray_menu_for = Some(app.exe);
        let l = self.layout(win);
        let anchor = l.rect_of(Hit::Tray).unwrap_or(l.tray);
        self.open_menu(win, anchor, entries);
    }

    /// Opens the context menu beside `anchor` (a bar-relative rect).
    fn open_menu(&mut self, win: Win, anchor: Rect, entries: Vec<menu::Entry>) {
        let (Some((w, _, mailbox)), Some(spot)) = (&self.menu, self.spot(win, anchor)) else {
            return;
        };
        *mailbox.borrow_mut() = Some(menu::Request {
            entries,
            at: spot.at,
            placement: match spot.edge {
                Edge::Bottom => menu::Placement::Above,
                Edge::Top => menu::Placement::Below,
                Edge::Left => menu::Placement::RightOf,
                Edge::Right => menu::Placement::LeftOf,
            },
            reply_to: win,
        });
        w.win().post(menu::SHOW, 0, 0);
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// The menu of app `i`, with `files` and tasks of its jump list.
    fn app_menu(&mut self, win: Win, i: usize, files: Vec<menu::Entry>) {
        use menu::Entry::*;
        let Some(app) = self.dock.apps.items.get(i) else {
            return;
        };
        let mut entries = vec![Header(String::from_utf16_lossy(&app.name))];
        if !files.is_empty() {
            entries.extend(files);
            entries.push(Separator);
        }
        if app.path.is_some() {
            entries.push(Item {
                id: MI_NEW_WINDOW,
                glyph: '\u{E710}',
                label: if app.windows.is_empty() {
                    "Open"
                } else {
                    "New window"
                }
                .into(),
                danger: false,
            });
        }
        if !(app.key.starts_with("hwnd:") || app.key.starts_with("pid:")) {
            entries.push(Item {
                id: MI_PIN,
                glyph: if app.pinned { '\u{E77A}' } else { '\u{E718}' },
                label: if app.pinned {
                    "Unpin from dock"
                } else {
                    "Pin to dock"
                }
                .into(),
                danger: false,
            });
        }
        let (id, windows) = (app.id(), app.windows.clone());
        if let [one] = windows.as_slice() {
            let tricks = self.trick_entries(*one);
            entries.push(Sub {
                glyph: '\u{E737}',
                picture: None,
                label: "Window".into(),
                entries: tricks,
            });
        }
        if !windows.is_empty() {
            entries.push(Separator);
            entries.push(Item {
                id: MI_CLOSE,
                glyph: '\u{E8BB}',
                label: match windows.len() {
                    1 => "Close window".to_string(),
                    n => format!("Close all {n} windows"),
                },
                danger: true,
            });
            // For an app that doesn't answer: behind a second click, since nothing is saved.
            if self.settings.end_task {
                entries.push(Sub {
                    glyph: '\u{EA39}',
                    picture: None,
                    label: "End task".into(),
                    entries: vec![
                        Header("What isn't saved is lost".into()),
                        Item {
                            id: MI_END,
                            glyph: '\u{EA39}',
                            label: "End it".into(),
                            danger: true,
                        },
                    ],
                });
            }
        }
        self.menu_for = Some(id);
        let Some(anchor) = self.layout(win).apps.get(i).copied() else {
            return;
        };
        self.open_menu(win, anchor, entries);
    }

    /// The Win+X power menu above the Start tile.
    fn winx_menu(&mut self, win: Win) {
        use menu::Entry::*;
        let mut entries = vec![Header("Power menu".into()), Letters(WINX_LETTERS)];
        for (i, (glyph, label, target, sep)) in WINX.iter().enumerate() {
            if *sep {
                entries.push(Separator);
            }
            entries.push(Item {
                id: MI_WINX + i,
                glyph: *glyph,
                label: (*label).into(),
                danger: target.starts_with("session:") && *label != "Lock",
            });
        }
        let eject = self.eject_entries();
        if !eject.is_empty() {
            entries.push(Separator);
            entries.extend(eject);
        }
        if !self.explorer {
            entries.push(Separator);
            entries.push(Item {
                id: MI_EXPLORER,
                glyph: '\u{EC50}',
                label: "Bring Windows' desktop back".into(),
                danger: false,
            });
        }
        let l = self.layout(win);
        let anchor = l.rect_of(Hit::Start).unwrap_or(l.start);
        self.open_menu(win, anchor, entries);
    }

    /// Starts Explorer as the shell again. It only becomes the shell when there is no other
    /// desktop, so CrowShell's goes first.
    fn bring_explorer_back(&mut self, win: Win) {
        self.calling_explorer = true;
        self.drop_marks();
        if let Some(h) = Hwnd::find_by_class("CrowShell.Desktop") {
            h.post(WM_CLOSE, 0, 0);
        }
        win.set_timer(TIMER_EXPLORER, EXPLORER_MS);
    }

    /// Explorer's arrangement of the desktop's icons, for when Explorer is not there: once
    /// after the start and then every hour.
    fn remember_desktop(&mut self) {
        let hour = crow_win32::clock::now().hour();
        if !self.explorer || self.remembered == Some(hour) {
            return;
        }
        let first = self.remembered.is_none();
        self.remembered = Some(hour);
        if first && !self.settled {
            // Explorer may still be starting: at the next minute (well before it is closed).
            self.settled = true;
            self.remembered = None;
            return;
        }
        if let Some(exe) = companion_path("crowshell-files.exe")
            && let Err(e) = crow_win32::shell::run(&exe, "--remember-desktop")
        {
            eprintln!("the desktop's icons are not remembered: {e}");
        }
    }

    fn winx_pick(&mut self, win: Win, i: usize) {
        let Some((_, _, target, _)) = WINX.get(i) else {
            return;
        };
        let r = if let Some(exe) = target.strip_prefix("crowshell:") {
            open_companion_args(exe, "ms-settings:")
        } else if let Some(exe) = target.strip_prefix("admin:") {
            crate::opening::run_as(exe, "")
        } else if *target == "launcher" {
            self.toggle_launcher(win);
            Ok(())
        } else if let Some(action) = target.strip_prefix("session:") {
            use crow_win32::session;
            match action {
                "lock" => session::lock(),
                "signout" => session::sign_out(),
                "sleep" => session::sleep(),
                "restart" => session::restart(),
                _ => session::shut_down(),
            }
        } else if *target == "terminal" {
            // CrowShell Terminal, or PowerShell where it is not next to the dock.
            open_companion("crowshell-terminal.exe", "powershell.exe")
        } else if *target == "terminal-admin" {
            let ours = companion_path("crowshell-terminal.exe");
            crate::opening::run_as(ours.as_deref().unwrap_or("powershell.exe"), "")
        } else {
            crate::opening::open(target)
        };
        if let Err(e) = r {
            failed(target, &e);
        }
    }

    fn clock_menu(&mut self, win: Win) {
        use menu::Entry::*;
        let entries = vec![
            Header("CrowShell".into()),
            Item {
                id: MI_SETTINGS,
                glyph: '\u{E713}',
                label: "Settings".into(),
                danger: false,
            },
            Item {
                id: MI_FILES,
                glyph: '\u{EC50}',
                label: "Files".into(),
                danger: false,
            },
            Item {
                id: MI_TASKS,
                glyph: '\u{E9D9}',
                label: "Tasks".into(),
                danger: false,
            },
            Item {
                id: MI_DATE_SETTINGS,
                glyph: '\u{E787}',
                label: "Date and time settings".into(),
                danger: false,
            },
            Separator,
            Item {
                id: MI_QUIT,
                glyph: '\u{E711}',
                label: if !self.explorer {
                    "Quit and bring Windows' desktop back"
                } else if self.stock.is_some() {
                    "Quit and restore the taskbar"
                } else {
                    "Quit CrowShell"
                }
                .into(),
                danger: true,
            },
        ];
        let anchor = self.layout(win).clock;
        self.open_menu(win, anchor, entries);
    }

    fn on_menu_pick(&mut self, win: Win, id: usize) {
        if self.jump_pick(id) || self.folder_pick(id) || self.trick_pick(win, id) {
            return;
        }
        if self.arrange_pick(id) {
            return;
        }
        if self.project_pick(id) || self.language_pick(win, id) || self.more_pick(win, id) {
            return;
        }
        if self.eject_pick(win, id) || self.desktop_pick(win, id) || self.dock_menu_pick(win, id) {
            return;
        }
        if id == MI_EXPLORER {
            self.bring_explorer_back(win);
            return;
        }
        if (MI_WINX..MI_WINX + WINX.len()).contains(&id) {
            self.winx_pick(win, id - MI_WINX);
            return;
        }
        match id {
            MI_QUIT => {
                QUIT.store(true, std::sync::atomic::Ordering::SeqCst);
                win.close();
            }
            MI_TRAY_OPEN | MI_TRAY_QUIT => {
                let exe = self.tray_menu_for.take();
                if let Some(app) = self
                    .tray_apps
                    .iter()
                    .find(|a| Some(&a.exe) == exe.as_ref())
                    .cloned()
                {
                    if id == MI_TRAY_OPEN {
                        self.open_tray_app(&app);
                    } else {
                        self.quit_tray_app(win, &app);
                    }
                }
            }
            MI_TASKS => {
                if let Err(e) = open_companion("crowshell-tasks.exe", "taskmgr.exe") {
                    eprintln!("could not start Tasks: {e}");
                }
            }
            MI_FILES => {
                if let Err(e) = open_companion("crowshell-files.exe", "explorer.exe") {
                    eprintln!("could not start Files: {e}");
                }
            }
            MI_SETTINGS => {
                if let Err(e) = open_companion("crowshell-settings.exe", "ms-settings:") {
                    eprintln!("could not start Settings: {e}");
                }
            }
            MI_DATE_SETTINGS => {
                if let Err(e) = open_companion_args("crowshell-settings.exe date", "ms-settings:") {
                    eprintln!("date settings: {e}");
                }
            }
            MI_NEW_WINDOW | MI_PIN | MI_CLOSE | MI_END => {
                let Some(key) = self.menu_for.take() else {
                    return;
                };
                let Some(app) = self.dock.apps.items.iter().find(|a| a.id() == key) else {
                    return;
                };
                match id {
                    MI_NEW_WINDOW => {
                        if let Some(p) = &app.path
                            && let Err(e) = crate::opening::open(p)
                        {
                            failed(p, &e);
                        }
                    }
                    MI_CLOSE => {
                        for h in &app.windows {
                            h.request_close();
                        }
                    }
                    MI_END => {
                        // (Not Windows' own, which shows a window that doesn't answer.)
                        let of = |h: &Hwnd| crow_win32::toplevel::program_of(*h);
                        let mut pids: Vec<u32> = app.windows.iter().filter_map(of).collect();
                        pids.sort_unstable();
                        pids.dedup();
                        // Never the dock itself.
                        pids.retain(|p| *p != std::process::id());
                        let name = String::from_utf16_lossy(&app.name);
                        for pid in pids {
                            if let Err(e) = crow_win32::procs::terminate(pid) {
                                failed(&name, &e);
                            }
                        }
                    }
                    _ => {
                        let app = apps::App {
                            key: app.key.clone(),
                            path: app.path.clone(),
                            name: app.name.clone(),
                            windows: Vec::new(),
                            pinned: app.pinned,
                            alone: None,
                        };
                        if self.dock.apps.toggle_pin(&app) {
                            pins::save(&self.dock.apps.pins);
                            let before = self.dock.apps.items.len();
                            self.refresh_apps(win);
                            if self.dock.apps.items.len() != before {
                                self.place(win);
                            } else {
                                self.request_frame(win);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Starts or stops PC info sampling to match the settings.
    fn apply_pc_info(&mut self, win: Win) {
        if self.settings.pc_info {
            if self.dock.pc.is_none() {
                self.dock.pc = Some((0.0, 0.0, None));
                self.sample_pc(win);
                win.set_timer(TIMER_PC, PC_FIRST_MS);
            }
        } else {
            win.kill_timer(TIMER_PC);
            self.numbers = Default::default();
            self.dock.pc = None;
            self.dock.pc_temp = None;
            self.pc_counters = None;
            self.pc_prev = None;
            self.gpu = None;
            self.gpu_watch = None;
            self.pc_hist = PcHistory::default();
            if let Some((w, _, _)) = &self.monitor {
                w.win().post(monitor_panel::HIDE, 0, 0);
            }
        }
    }

    /// A volume or media key: apply it and show the pop-up above the dock under the cursor.
    fn media_key(&mut self, win: Win, a: crow_win32::winkey::Action) {
        use crow_win32::winkey::Action;
        let content = match a {
            Action::VolumeUp | Action::VolumeDown | Action::VolumeMute => {
                // There was none yet when the dock started.
                if self.audio.is_none() {
                    self.audio = crow_win32::audio::Volume::open(win, NOTIFY_AUDIO).ok();
                }
                let Some(audio) = &mut self.audio else {
                    return;
                };
                // Windows' sound service was started again since.
                if audio.get().is_none() {
                    audio.rebind();
                }
                let now = audio.get();
                if let Some((level, muted)) = now {
                    match a {
                        Action::VolumeMute => audio.set_mute(!muted),
                        _ => {
                            let step = if a == Action::VolumeUp { 0.02 } else { -0.02 };
                            audio.set_level(((level + step) * 50.0).round() / 50.0);
                            if muted {
                                audio.set_mute(false); // as Windows does
                            }
                        }
                    }
                }
                osd::Content::Volume(audio.get())
            }
            _ => {
                let Some(m) = &self.media else { return };
                let cur = m.current();
                let what = match a {
                    Action::MediaNext => {
                        m.next();
                        "Next track"
                    }
                    Action::MediaPrevious => {
                        m.previous();
                        "Previous track"
                    }
                    Action::MediaStop => {
                        m.stop();
                        "Stopped"
                    }
                    _ => {
                        m.toggle();
                        if cur.as_ref().is_some_and(|c| c.playing) {
                            "Paused"
                        } else {
                            "Playing"
                        }
                    }
                };
                let (title, artist, playing) = cur
                    .map(|c| (c.title, c.artist, c.playing))
                    .unwrap_or_default();
                osd::Content::Media(title, artist, playing, what)
            }
        };
        self.show_osd(win, content);
    }

    /// The pop-up above the dock on the monitor under the cursor.
    fn show_osd(&self, win: Win, content: osd::Content) {
        // Above the dock on the monitor under the cursor (a mirror's, or this one).
        let cursor = monitor::cursor();
        let rect = cursor
            .and_then(|(x, y)| {
                self.mirrors.iter().find(|m| {
                    x >= m.mon.monitor.left
                        && x < m.mon.monitor.right
                        && y >= m.mon.monitor.top
                        && y < m.mon.monitor.bottom
                })
            })
            .and_then(|m| Some((m.rect?, m.window.win())))
            .or(self.rect.map(|r| (r, win)));
        let (Some((rect, on)), Some((w, _, mailbox))) = (rect, &self.osd) else {
            return;
        };
        let d = self.shape.dpi(on.dpi());
        let (ox, oy) = self.shape.origin();
        let bar = Rect::new(
            0.0,
            0.0,
            dpi::to_dips(rect.width(), d) - 2.0 * ox,
            dpi::to_dips(rect.height(), d) - 2.0 * oy,
        );
        let spot = self.shape.spot(rect, bar, d);
        *mailbox.borrow_mut() = Some(osd::Request { content, spot });
        w.win().post(osd::SHOW, 0, 0);
    }

    /// Opens the window switcher (Alt+Tab) on the monitor under the cursor, with the windows
    /// most recently used first and the next (or last) one selected.
    fn open_switcher(&mut self, forward: bool, stay: bool) {
        let Some((w, _, mailbox)) = &self.switcher else {
            return;
        };
        let me = std::process::id();
        let mut windows: Vec<Hwnd> = crow_win32::toplevel::enumerate()
            .into_iter()
            .filter(|h| crow_win32::toplevel::in_switcher(*h))
            .filter(|h| h.process_id() != Some(me))
            .collect();
        self.of_desktops(&mut windows);
        let front = crow_win32::hwnd::foreground().map(|h| match windows.contains(&h) {
            true => h,
            false => crow_win32::otherwin::root_owner(h),
        });
        apps::most_recent_first(&mut windows, front, |h| self.dock.apps.last_used(h));
        let n = windows.len();
        let selected = match (forward, n) {
            (_, 0 | 1) => 0,
            (true, _) => 1,
            (false, _) => n - 1,
        };
        let work = monitor::cursor()
            .and_then(|(x, y)| monitor::containing(x, y))
            .or_else(monitor::primary)
            .map(|m| m.work)
            .unwrap_or_default();
        *mailbox.borrow_mut() = Some(switcher::Request {
            windows,
            selected,
            work,
            stay,
        });
        w.win().post(switcher::SHOW, 0, 0);
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Quick settings above the status card (also Win+A), or closes it.
    fn toggle_quick(&mut self, win: Win) {
        if self.quick_open {
            if let Some((w, _, _)) = &self.quick {
                w.win().post(quick_panel::HIDE, 0, 0);
            }
            return;
        }
        if self
            .quick_closed_at
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400))
        {
            return;
        }
        self.quick_open = self.push_quick(win, quick_panel::SHOW);
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    fn quick_state(&mut self) -> quick_panel::State {
        let devices = crow_win32::sound::devices().unwrap_or_default();
        self.quick_outputs = devices
            .iter()
            .filter(|d| d.output)
            .map(|d| d.id.clone())
            .collect();
        let outputs = devices
            .iter()
            .filter(|d| d.output)
            .map(|d| (d.name.clone(), d.default))
            .collect();
        let out = devices.iter().find(|d| d.output && d.default);
        let mic = devices.iter().find(|d| !d.output && d.default);
        let battery = crow_win32::power::status();
        quick_panel::State {
            night: self.settings.night_on,
            quiet: self.settings.quiet,
            colors: crow_config::magnifier::Magnifier::load().filter_on,
            tiles: self.settings.quick_tiles(),
            volume: self.audio.as_ref().and_then(|a| a.get()),
            output: out
                .map(|d| d.name.clone())
                .unwrap_or_else(|| "No output device".into()),
            outputs,
            mic_muted: mic.and_then(|m| m.volume.map(|v| v.1)),
            media: self
                .media
                .as_ref()
                .and_then(|m| m.current())
                .map(|n| (n.title, n.artist, n.playing)),
            network: match &self.dock.network {
                Some(n) => (
                    if n.name.is_empty() {
                        "Connected".into()
                    } else {
                        n.name.clone()
                    },
                    true,
                ),
                None => ("Offline".into(), false),
            },
            wifi_ssid: self
                .dock
                .network
                .as_ref()
                .filter(|n| matches!(n.kind, crow_win32::network::Kind::Wifi(_)))
                .map(|n| n.name.clone()),
            battery: battery.battery.map(|b| (b, battery.charging)),
            user: crow_win32::session::display_name(),
        }
    }

    fn push_quick(&mut self, win: Win, msg: u32) -> bool {
        let Some(spot) = self.spot_of(win, Hit::Volume) else {
            return false;
        };
        let state = self.quick_state();
        let Some((w, _, mailbox)) = &self.quick else {
            return false;
        };
        *mailbox.borrow_mut() = Some(quick_panel::Request {
            state,
            spot,
            reply_to: win,
        });
        w.win().post(msg, 0, 0);
        true
    }

    fn on_quick_pick(&mut self, win: Win, w: usize, l: isize) {
        use quick_panel::Pick;
        let Some(p) = Pick::from_wparam(w) else {
            return;
        };
        let mut refresh = true;
        match p {
            Pick::Volume => {
                if let Some(a) = &self.audio {
                    a.set_level(l as f32 / 100.0);
                }
            }
            Pick::Output => {
                // -1: the list opened or closed (fresh data and placement below).
                if l >= 0
                    && let Some(id) = self.quick_outputs.get(l as usize).cloned()
                    && let Err(e) = crow_win32::sound::set_default(&id)
                {
                    eprintln!("default output not changed ({e}); opening Sound settings");
                    let _ = open_companion_args("crowshell-settings.exe sound", "ms-settings:");
                }
            }
            Pick::Mute => {
                if let (Some(a), Some((_, muted))) =
                    (&self.audio, self.audio.as_ref().and_then(|a| a.get()))
                {
                    a.set_mute(!muted);
                }
            }
            Pick::MicMute => {
                let devices = crow_win32::sound::devices().unwrap_or_default();
                if let Some(m) = devices.iter().find(|d| !d.output && d.default)
                    && let Some((_, muted)) = m.volume
                {
                    let _ = crow_win32::sound::set_mute(&m.id, !muted);
                }
            }
            Pick::Devices => {
                refresh = false;
                let _ = open_companion_args("crowshell-settings.exe mouse", "");
            }
            Pick::PlayPause => {
                if let Some(m) = &self.media {
                    m.toggle();
                }
            }
            Pick::Next => {
                if let Some(m) = &self.media {
                    m.next();
                }
            }
            Pick::Previous => {
                if let Some(m) = &self.media {
                    m.previous();
                }
            }
            Pick::NightLight => {
                refresh = false;
                self.set_night(l != 0);
                self.check_night(win);
            }
            Pick::Quiet => {
                refresh = false;
                self.settings = Settings::load();
                hide_windows_apps(&self.settings);
                self.settings.quiet = l != 0;
                if let Err(e) = self.settings.save() {
                    eprintln!("settings not saved: {e}");
                }
            }
            Pick::Colors => {
                refresh = false;
                self.toggle_colors(win);
            }
            Pick::Magnifier => {
                use crow_win32::magnify::{Command, running, tell};
                refresh = false;
                if running() {
                    tell(Command::Off);
                } else if let Err(e) = open_companion_args("crowshell-magnifier.exe --in", "") {
                    eprintln!("magnifier: {e}");
                }
            }
            Pick::Tile
                if quick_panel::TILES
                    .get(l as usize)
                    .is_some_and(|t| t.2 == quick_panel::SNIP) =>
            {
                refresh = false;
                self.screenshot(win, snip::Mode::Region);
            }
            Pick::Tile => {
                refresh = false;
                if let Some((_, _, target)) = quick_panel::TILES.get(l as usize) {
                    let r = match target.strip_prefix("crowshell:") {
                        Some(exe) => open_companion_args(exe, "ms-settings:"),
                        None => crate::opening::open(target),
                    };
                    if let Err(e) = r {
                        failed(target, &e);
                    }
                }
            }
            Pick::Lock | Pick::Sleep | Pick::Restart | Pick::ShutDown => {
                refresh = false;
                use crow_win32::session;
                let r = match p {
                    Pick::Lock => session::lock(),
                    Pick::Sleep => session::sleep(),
                    Pick::Restart => session::restart(),
                    _ => session::shut_down(),
                };
                if let Err(e) = r {
                    eprintln!("power action failed: {e}");
                }
            }
        }
        if refresh && self.quick_open && p != Pick::Volume {
            self.push_quick(win, quick_panel::UPDATE);
        }
    }

    /// The calendar above the date card (also Win+N), or closes it.
    /// The emoji picker above the middle of the dock, or closes it.
    fn toggle_emoji(&mut self, win: Win) {
        if self.emoji_open {
            if let Some((w, _, _)) = &self.emoji {
                w.win().post(emoji_panel::HIDE, 0, 0);
            }
            return;
        }
        if self
            .emoji_closed_at
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400))
        {
            return;
        }
        let Some(spot) = self.middle(win) else { return };
        let target =
            crow_win32::hwnd::foreground().filter(|h| h.process_id() != Some(std::process::id()));
        if let Some((w, _, mailbox)) = &self.emoji {
            *mailbox.borrow_mut() = Some(emoji_panel::Request {
                spot,
                target,
                reply_to: win,
            });
            w.win().post(emoji_panel::SHOW, 0, 0);
            self.emoji_open = true;
        }
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// The screenshot tool over the monitor under the cursor.
    fn screenshot(&mut self, win: Win, mode: snip::Mode) {
        let Some((w, _, mailbox)) = &self.snip else {
            return;
        };
        if mode == snip::Mode::Film && snip::stop_film() {
            return;
        }
        let Some(m) = monitor::cursor()
            .and_then(|(x, y)| monitor::containing(x, y))
            .or_else(monitor::primary)
        else {
            return;
        };
        *mailbox.borrow_mut() = Some(snip::Request {
            monitor: m.monitor,
            mode,
            reply_to: win,
        });
        w.win().post(snip::SHOW, 0, 0);
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Task View over the monitor under the cursor, or closes it.
    fn toggle_taskview(&mut self, win: Win) {
        let Some((w, _, mailbox)) = &self.taskview else {
            return;
        };
        if self.taskview_open {
            w.win().post(taskview::HIDE, 0, 0);
            return;
        }
        let me = std::process::id();
        let windows: Vec<Hwnd> = crow_win32::toplevel::enumerate()
            .into_iter()
            .filter(|h| crow_win32::toplevel::in_switcher(*h))
            .filter(|h| h.process_id() != Some(me) && !self.multitask.is_away(*h))
            .collect();
        let Some(MonitorRects { monitor, work }) = monitor::cursor()
            .and_then(|(x, y)| monitor::containing(x, y))
            .or_else(monitor::primary)
        else {
            return;
        };
        *mailbox.borrow_mut() = Some(taskview::Request {
            desktops: self.desktop_cards(),
            everywhere: self.on_every_desktop(&windows),
            display: monitor,
            windows,
            work,
            reply_to: win,
        });
        w.win().post(taskview::SHOW, 0, 0);
        self.taskview_open = true;
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Minimizes every window the dock lists that is not minimized; returns them, the one on
    /// top first.
    fn minimize_all(&mut self) -> Vec<Hwnd> {
        let mut shown = self.open_windows();
        shown.retain(|h| h.minimize());
        shown
    }

    /// The windows the dock lists that aren't minimized, the one on top first.
    fn open_windows(&self) -> Vec<Hwnd> {
        let listed = |h: &Hwnd| self.dock.list.entries.iter().any(|e| e.hwnd == *h);
        let mut open = crow_win32::toplevel::enumerate();
        open.retain(|h| !h.is_minimized() && listed(h));
        open
    }

    /// Win+D, as Windows does it: minimize every window, and on the next press bring back the
    /// ones it minimized (with the one that was in front on top), unless one was brought back
    /// by hand or opened in between, which starts over.
    fn show_desktop(&mut self) {
        let before = self.open_windows();
        if let Some((saved, front, stayed)) = self.desktop_shown.take() {
            let listed: Vec<Hwnd> = saved
                .into_iter()
                .filter(|h| self.dock.list.entries.iter().any(|e| e.hwnd == *h))
                .collect();
            let as_left = before.iter().all(|h| stayed.contains(h));
            if !listed.is_empty() && as_left {
                for h in listed.iter().rev() {
                    if Some(*h) != front {
                        h.restore();
                    }
                }
                if let Some(f) = front.filter(|f| listed.contains(f)) {
                    f.activate();
                }
                return;
            }
        }
        let front = self.dock.list.foreground;
        let shown = self.minimize_all();
        if !shown.is_empty() {
            // Those that couldn't be minimized.
            let stayed = before.into_iter().filter(|h| !shown.contains(h)).collect();
            self.desktop_shown = Some((shown, front, stayed));
        }
    }

    /// Opens clipboard history above the Start tile, or closes it.
    fn toggle_clipboard(&mut self, win: Win) {
        if self.clip_open {
            if let Some((w, _, _)) = &self.clip_panel {
                w.win().post(clip_panel::HIDE, 0, 0);
            }
            return;
        }
        if self
            .clip_closed_at
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400))
        {
            return;
        }
        let Some(spot) = self.spot_of(win, Hit::Start) else {
            return;
        };
        self.clip_target =
            crow_win32::hwnd::foreground().filter(|h| h.process_id() != Some(std::process::id()));
        if let Some((w, _, mailbox)) = &self.clip_panel {
            *mailbox.borrow_mut() = Some(clip_panel::Request {
                spot,
                reply_to: win,
            });
            w.win().post(clip_panel::SHOW, 0, 0);
            self.clip_open = true;
        }
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Puts a history item on the clipboard, brings back the window the user came from, and
    /// pastes into it (Ctrl+V a moment later, once it is in front).
    fn paste_clip(&mut self, win: Win, id: u64) {
        let content = self.clip.borrow().get(id).map(|i| i.content.clone());
        let r = match content {
            Some(clip_history::Content::Text(t)) => crow_win32::clipboard::set_text(win, &t),
            Some(clip_history::Content::Image { dib, .. }) => match dib.bytes() {
                Some(dib) => crow_win32::clipboard::set_dib(win, &dib),
                None => return,
            },
            None => return,
        };
        if let Err(e) = r {
            eprintln!("clipboard: could not set the item: {e}");
            return;
        }
        if let Some(h) = self.clip_target.take() {
            if h.is_minimized() {
                h.show_restored();
            }
            h.activate();
            win.kill_timer(TIMER_PASTE);
            win.set_timer(TIMER_PASTE, PASTE_DELAY_MS);
        }
    }

    fn toggle_calendar(&mut self, win: Win) {
        if self.calendar_open {
            if let Some((w, _, _)) = &self.calendar {
                w.win().post(calendar_panel::HIDE, 0, 0);
            }
            return;
        }
        if self
            .calendar_closed_at
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400))
        {
            return;
        }
        let Some(spot) = self.spot_of(win, Hit::Date) else {
            return;
        };
        if let Some((w, _, mailbox)) = &self.calendar {
            *mailbox.borrow_mut() = Some(calendar_panel::Request {
                spot,
                weeks: self.settings.weeks,
                reply_to: win,
            });
            w.win().post(calendar_panel::SHOW, 0, 0);
            self.calendar_open = true;
        }
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Opens the system monitor above the PC card, or closes it.
    fn toggle_monitor(&mut self, win: Win) {
        if self.monitor_open {
            if let Some((w, _, _)) = &self.monitor {
                w.win().post(monitor_panel::HIDE, 0, 0);
            }
            return;
        }
        // The click that closed it (by taking focus away) must not open it again.
        if self
            .monitor_closed_at
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400))
        {
            return;
        }
        self.gpu_watch = self.gpu.as_ref().and_then(|g| g.watch(win, NOTIFY_SENSORS));
        if self.gpu_watch.is_some() {
            // Until its first answer, in a moment: what is known.
            self.pc_hist.sensors.get_or_insert_default().temp_c = self
                .gpu
                .as_ref()
                .and_then(|g| g.celsius())
                .map(|t| t.round() as u32);
        }
        self.monitor_open = self.push_monitor(win, monitor_panel::SHOW);
        if !self.monitor_open {
            self.gpu_watch = None;
        }
        self.numbers_back(win); // it reads them though no dock is seen
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
    }

    /// Sends the monitor its data (`msg`: SHOW or UPDATE). Returns whether it was sent.
    fn push_monitor(&mut self, win: Win, msg: u32) -> bool {
        let (Some((w, _, mailbox)), Some(spot)) = (&self.monitor, self.spot_of(win, Hit::Pc))
        else {
            return false;
        };
        let h = &self.pc_hist;
        let mem = crow_win32::procs::memory();
        let snap = monitor_panel::Snapshot {
            cpu: h.cpu.iter().copied().collect(),
            ram: h.ram.iter().copied().collect(),
            gpu: h.gpu.iter().copied().collect(),
            down: h.down.iter().copied().collect(),
            up: h.up.iter().copied().collect(),
            cores: h.cores.clone(),
            cpu_name: h.cpu_name.clone(),
            cpu_temp: h.cpu_temp,
            ram_used: mem.map_or(0, |m| m.total - m.available),
            ram_total: mem.map_or(0, |m| m.total),
            gpu_name: h.gpu_name.clone(),
            sensors: h.sensors,
            top: top_memory(5),
            drives: crow_win32::files::drives()
                .into_iter()
                .filter_map(|d| Some((d.root, d.free?, d.total?)))
                .collect(),
        };
        *mailbox.borrow_mut() = Some(monitor_panel::Request {
            snap,
            spot,
            reply_to: win,
        });
        w.win().post(msg, 0, 0);
        true
    }

    fn sample_pc(&mut self, win: Win) {
        let mut cpu = self.dock.pc.map_or(0.0, |p| p.0);
        let first = self.pc_prev.is_none();
        if let Some((idle, busy)) = crow_win32::procs::system_times() {
            if let Some((pi, pb)) = self.pc_prev {
                let (di, db) = (
                    idle.saturating_sub(pi) as f32,
                    busy.saturating_sub(pb) as f32,
                );
                if di + db > 0.0 {
                    cpu = db / (di + db) * 100.0;
                }
            }
            self.pc_prev = Some((idle, busy));
        }
        let ram = crow_win32::procs::memory().map_or(0.0, |m| {
            (m.total - m.available) as f32 / m.total.max(1) as f32 * 100.0
        });
        // Not the first time, when the dock is about to appear: opening them takes a while.
        if self.pc_counters.is_none() && !first {
            self.pc_counters = crow_win32::perflib::PcLoad::open().ok();
        }
        let gpu_card = self.gpu.get_or_insert_with(|| {
            let read = self.cards.take().and_then(|rx| rx.recv().ok());
            let (cards, cpu) = read.unwrap_or_else(read_cards);
            let card = gpu::Gpu::open(cards);
            self.pc_hist.cpu_name = cpu;
            self.pc_hist.gpu_name = card.name.clone();
            card
        });
        let sample = self.pc_counters.as_mut().map(|c| c.sample());
        let sensors = gpu_card.sensors();
        let gpu_temp = match sensors {
            Some(s) => s.temp_c.map(|t| t as f32),
            None => gpu_card.celsius(),
        };
        let gpu = sample.as_ref().and_then(|s| s.gpu).map(|g| g as f32);
        self.numbers.counted = sample.as_ref().map(|s| (s.net_down, s.net_up));
        let h = &mut self.pc_hist;
        h.push(cpu, ram, gpu, sample.as_ref());
        if sensors.is_some() {
            h.sensors = sensors;
        }
        h.cpu_temp = sample.as_ref().and_then(|s| s.thermal_c).map(|t| t as f32);
        let temp = match (h.cpu_temp, gpu_temp) {
            (Some(t), _) => Some((t, "CPU °C")),
            (None, Some(g)) => Some((g, "GPU °C")),
            _ => None,
        };
        let temp_changed = temp.map(|t| t.0.round() as i32)
            != self.dock.pc_temp.map(|t| t.0.round() as i32)
            || temp.is_some() != self.dock.pc_temp.is_some();
        let width_changed = temp.is_some() != self.dock.pc_temp.is_some();
        self.dock.pc_temp = temp;
        // With a helper reading the sensors, the panel is updated when it answers.
        if self.monitor_open && !self.gpu_watch.as_ref().is_some_and(gpu::Watch::ask) {
            self.push_monitor(win, monitor_panel::UPDATE);
        }
        if width_changed {
            win.post(RELAYOUT, 0, 0);
        } else if temp_changed {
            self.request_pc_frame(win);
        }
        let new = Some((cpu, ram, gpu));
        let rounded = |p: Option<(f32, f32, Option<f32>)>| {
            p.map(|(a, b, c)| {
                (
                    a.round() as i32,
                    b.round() as i32,
                    c.map(|c| c.round() as i32),
                )
            })
        };
        if rounded(new) != rounded(self.dock.pc) {
            self.dock.pc = new;
            self.request_pc_frame(win);
        } else {
            self.dock.pc = new;
        }
    }

    /// Settings saved by CrowShell Settings: re-read and apply what changed.
    /// Starts or stops the wallpaper changing by itself.
    fn arm_wallpaper(&self, win: Win) {
        win.kill_timer(TIMER_WALLPAPER);
        if self.settings.wallpaper_rotate && self.measure.is_none() {
            win.set_timer(
                TIMER_WALLPAPER,
                rotate::wait(self.settings.wallpaper_seconds),
            );
        }
    }

    fn on_settings_changed(&mut self, win: Win) {
        let new = Settings::load();
        let old = core::mem::replace(&mut self.settings, new);
        hide_windows_apps(&self.settings);
        if old.night_schedule != self.settings.night_schedule {
            self.night_hours = None;
        }
        self.correct_colors();
        self.check_night(win);
        self.look_at_alarms(win);
        let rotation = |s: &Settings| (s.wallpaper_rotate, s.wallpaper_seconds);
        if rotation(&old) != rotation(&self.settings) {
            self.arm_wallpaper(win);
        }
        let look = crow_render::glass::get();
        if crow_ui::glass::load() != look {
            for m in &mut self.mirrors {
                (m.glass, m.glass_image) = (None, None);
            }
            (self.glass, self.glass_image) = (None, None);
            self.reserve(win);
        }
        let want_hidden = self.settings.replace_taskbar && !self.keep_taskbar;
        if want_hidden && self.stock.is_none() {
            match StockTaskbar::hide() {
                Ok(s) => self.stock = Some(s),
                Err(e) => eprintln!("stock taskbar left as it is: {e}"),
            }
        } else if !want_hidden && self.stock.is_some() {
            self.stock = None; // restores the stock taskbar
        }
        if !self.settings.previews {
            self.hide_preview(win);
        }
        if !self.settings.tooltips
            && let Some(t) = self.tooltip.as_mut()
        {
            t.hide();
        }
        let most = match self.settings.clip_history {
            true => self.settings.clip_most as usize,
            false => 0,
        };
        self.clip.borrow_mut().keep(most);
        self.tip_for = None;
        self.apply_desktop();
        let pc_changed = old.pc_info != self.settings.pc_info;
        self.apply_look();
        let shape = Shape::of(&self.settings);
        let moved = core::mem::replace(&mut self.shape, shape) != shape
            || old.autohide != self.settings.autohide;
        if moved {
            self.mirrors.clear(); // their bands are on the old edge
        }
        if old.shows_seconds() != self.settings.shows_seconds() || old.bar != self.settings.bar {
            self.apply_seconds(win);
            self.update_clock(win);
        }
        self.refresh_apps(win);
        self.apply_pc_info(win);
        self.apply_bar(win);
        self.apply_tray_host(win);
        self.apply_marks(win);
        self.apply_shortcuts(win);
        self.refresh_tray_icons(win);
        self.refresh_language(win, false);
        self.apply_win_key(win);
        self.apply_tricks(win);
        self.apply_multitask(win);
        self.apply_snapping(win);
        self.check_plan();
        if old.dock_display != self.settings.dock_display
            || old.all_displays != self.settings.all_displays
            || old.replace_taskbar != self.settings.replace_taskbar
            || pc_changed
            || moved
        {
            // Move the band (new display, or the taskbar's space changed): register afresh.
            self.register_appbar(win);
            self.band = None;
            self.glass = None;
            self.reserve(win);
        } else {
            self.place(win);
        }
    }

    /// How the dock looks, by the settings.
    fn apply_look(&mut self) {
        self.dock.look(&self.settings);
    }

    /// Starts CrowShell's desktop (`crowshell-files --desktop`) when the setting is on and it
    /// isn't running; closes it (posted WM_CLOSE) when the setting is off.
    fn apply_desktop(&self) {
        let open = crow_win32::Hwnd::find_by_class("CrowShell.Desktop");
        match (self.settings.desktop || !self.explorer, open) {
            (true, None) => {
                if let Err(e) = open_companion_now("crowshell-files.exe --desktop", "") {
                    eprintln!("could not start the desktop: {e}");
                }
            }
            (false, Some(h)) => {
                h.post(crow_win32::msg::WM_CLOSE, 0, 0);
            }
            _ => {}
        }
    }

    /// Notes whether Explorer runs, and does what it does not do when it doesn't.
    fn look_for_explorer(&mut self) {
        // Explorer is the shell when it has a taskbar; its process alone may be a window of
        // files.
        self.explorer_tray = crow_win32::taskbar::primary();
        if self.explorer_tray.is_some() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(startup_apps_ran);
        }
        self.awaiting &= self.explorer_tray.is_none();
        self.explorer = self.explorer_tray.is_some() || self.awaiting;
        if !self.explorer
            && let Err(e) = crow_win32::taskbar::hide_minimized_windows()
        {
            eprintln!("minimized windows stay visible: {e}");
        }
        if !self.explorer {
            crow_win32::taskbar::park_minimized_windows();
        }
        let banners = !self.explorer || self.settings.banners;
        if !banners {
            self.banner = None;
        } else if self.banner.is_none() {
            match create_banner() {
                Ok(b) => self.banner = Some(b),
                Err(e) => eprintln!("notification banners unavailable: {e}"),
            }
        }
    }

    /// Explorer started (again), or is gone: its new taskbar forgot our appbar and is
    /// visible, or there is no taskbar and no desktop.
    fn on_shell_changed(&mut self, win: Win) {
        win.kill_timer(TIMER_SHELL);
        let before = (self.explorer, self.explorer_tray);
        self.look_for_explorer();
        if self.explorer && !before.0 {
            self.explorer_came(win);
        }
        self.look_for_shortcut_keys(win);
        if !self.explorer && before == (false, None) && self.later {
            // Only the desktop or the tray said they are new: as it was.
            self.apply_desktop();
            return;
        }
        if debug() {
            eprintln!("shell: Explorer is running: {}", self.explorer);
        }
        self.apply_tray_host(win); // a dock that waited for Explorer has none yet
        self.apply_multitask(win);
        self.apply_snapping(win);
        if self.explorer {
            self.calling_explorer = false;
            self.own_work.clear();
        }
        match &self.stock {
            Some(s) => s.reapply(),
            None if self.explorer && self.settings.replace_taskbar && !self.keep_taskbar => {
                match StockTaskbar::hide() {
                    Ok(s) => self.stock = Some(s),
                    Err(e) => eprintln!("stock taskbar left as it is: {e}"),
                }
            }
            None => {}
        }
        self.apply_desktop();
        self.apply_marks(win);
        self.apply_shortcuts(win);
        self.register_appbar(win);
        self.band = None;
        self.mirrors.clear(); // re-created with fresh appbars by reserve
        self.reserve(win);
        self.update_fullscreen(win);
    }

    /// Reserves the band on the dock's edge of its monitor, rebuilds the glass for it, and
    /// places the dock.
    fn reserve(&mut self, win: Win) {
        self.hdr = crow_win32::display::hdr_at_positions();
        // Win+arrows snap windows only when Explorer is not there to do it.
        crow_win32::winkey::set_snap(!self.explorer);
        let Some(mon) = dock_monitor(&monitor::all(), self.settings.dock_display) else {
            eprintln!("primary monitor unavailable");
            return;
        };
        let d = self.d(win);
        let shape = self.shape;
        let thickness = dpi::to_px(shape.band(), d);
        let band = match &self.appbar {
            _ if self.measure.is_some() || self.hides() => shape.edge_of(mon.monitor, thickness),
            Some(ab) => {
                // A notification can follow our own SETPOS; set again only if the answer
                // changed, so two appbars cannot ping-pong.
                let wanted = ab.query(shape.side(), mon.monitor, thickness);
                if debug() {
                    eprintln!(
                        "appbar: band {:?}, granted {wanted:?}, work area {:?}",
                        self.band, mon.work
                    );
                }
                if Some(wanted) == self.band {
                    wanted
                } else {
                    self.band_tries = 0;
                    win.set_timer(TIMER_BAND, BAND_CHECK_MS);
                    ab.reserve(shape.side(), mon.monitor, thickness)
                }
            }
            None => {
                // Nothing manages appbars (Explorer isn't running): keep the work area
                // ourselves, so maximized windows stop above the dock; the whole monitor comes
                // back on exit. With Explorer the appbar above does this.
                let work = shape.rest_of(mon.monitor, thickness);
                if !self.own_work.contains(&mon.monitor) {
                    self.own_work.push(mon.monitor);
                }
                if mon.work != work
                    && let Err(e) = crow_win32::workarea::set(work)
                {
                    eprintln!("work area left as it is: {e}");
                }
                shape.edge_of(mon.monitor, thickness)
            }
        };
        if self.band != Some(band) || self.mon != Some(mon) || self.glass.is_none() {
            self.rebuild_glass(mon, band, d);
        }
        self.mon = Some(mon);
        self.band = Some(band);
        self.place(win);
        self.sync_mirrors(win);
        let docks: Vec<PxRect> = core::iter::once(mon.monitor)
            .chain(self.mirrors.iter().map(|m| m.mon.monitor))
            .collect();
        let takes = !self.hides();
        self.give_work_back(|m| takes && docks.contains(&m));
        if self.measure.is_none() {
            self.show_docks(win);
        }
    }

    /// Gives the whole monitor back to windows where the dock took its band off the work area
    /// itself and no longer is (`keep`: where it still is).
    fn give_work_back(&mut self, keep: impl Fn(PxRect) -> bool) {
        let now = monitor::all();
        self.own_work.retain(|&m| {
            if keep(m) {
                return true;
            }
            // A monitor that went, or changed its resolution, has its work area anew.
            if now.iter().any(|(x, _)| x.monitor == m)
                && let Err(e) = crow_win32::workarea::set(m)
            {
                eprintln!("work area left as it is: {e}");
            }
            false
        });
    }

    /// Explorer was asked for the dock's band a moment ago: when the work area still reaches
    /// into it (the request got lost, or an app that does not answer holds Explorer up), asks
    /// again, and after a few times takes the band off the work area itself. Otherwise
    /// maximized windows would cover the dock and count as fullscreen.
    fn check_band(&mut self, win: Win) {
        let (Some(ab), Some(band), Some(mon)) = (&self.appbar, self.band, self.mon) else {
            return;
        };
        let now = monitor::all()
            .into_iter()
            .map(|(m, _)| m)
            .find(|m| m.monitor == mon.monitor);
        let Some(now) = now.filter(|m| overlap(m.work, band)) else {
            self.band_tries = 0;
            return;
        };
        self.band_tries += 1;
        if self.band_tries <= 3 {
            eprintln!("the dock's band is not reserved: asking again");
            let thick = if self.shape.upright() {
                band.width()
            } else {
                band.height()
            };
            ab.reserve(self.shape.side(), mon.monitor, thick);
            win.set_timer(TIMER_BAND, BAND_CHECK_MS * self.band_tries);
        } else {
            eprintln!("the dock's band is not reserved: taking it off the work area");
            let work = match self.shape.edge {
                Edge::Bottom => PxRect {
                    bottom: band.top,
                    ..now.work
                },
                Edge::Top => PxRect {
                    top: band.bottom,
                    ..now.work
                },
                Edge::Left => PxRect {
                    left: band.right,
                    ..now.work
                },
                Edge::Right => PxRect {
                    right: band.left,
                    ..now.work
                },
            };
            if let Err(e) = crow_win32::workarea::set(work) {
                eprintln!("work area left as it is: {e}");
            }
        }
    }

    /// Creates, moves or removes the docks on the other monitors.
    fn sync_mirrors(&mut self, win: Win) {
        let others: Vec<MonitorRects> = if self.settings.all_displays {
            monitor::all()
                .into_iter()
                .map(|(m, _)| m)
                .filter(|m| Some(m.monitor) != self.mon.map(|x| x.monitor))
                .collect()
        } else {
            Vec::new()
        };
        if self.mirrors.len() != others.len()
            || self
                .mirrors
                .iter()
                .zip(&others)
                .any(|(a, b)| a.mon.monitor != b.monitor)
        {
            self.mirrors.clear(); // drops windows and appbars
            if self.mirror_class.is_none() && !others.is_empty() {
                self.mirror_class = WindowClass::register(MIRROR_CLASS).ok();
            }
            let Some(class) = &self.mirror_class else {
                return;
            };
            for (i, mon) in others.into_iter().enumerate() {
                let opts = WindowOptions {
                    title: "CrowShell dock".into(),
                    kind: WindowKind::LayeredDock,
                    width_dips: 200.0,
                    height_dips: self.shape.band(),
                    no_redirection_bitmap: false,
                };
                let Ok(window) =
                    Window::create(class, &opts, Box::new(mirror::Handler::new(i, win)))
                else {
                    continue;
                };
                let w = window.win();
                let appbar = if self.hides() {
                    None
                } else {
                    AppBar::register(w, mirror::APPBAR).ok()
                };
                let surface = LayeredSurface::new(w);
                window.show();
                self.mirrors.push(mirror::Mirror {
                    drops: quick::Drops::on(w),
                    window,
                    surface,
                    appbar,
                    mon,
                    band: None,
                    rect: None,
                    glass: None,
                    glass_image: None,
                });
            }
        }
        for i in 0..self.mirrors.len() {
            self.reserve_mirror(i);
        }
        if let Some(st) = &self.stock {
            st.set_secondaries(!self.mirrors.is_empty());
        }
        if !self.fullscreen.is_empty() {
            self.apply_fullscreen(win);
        }
    }

    /// Reserves a mirror's band on its monitor, builds its glass and places it.
    fn reserve_mirror(&mut self, i: usize) {
        let width = {
            let Some(m) = self.mirrors.get(i) else { return };
            let d = self.shape.dpi(m.window.win().dpi());
            let shape = self.shape;
            let thickness = dpi::to_px(shape.band(), d);
            let band = match &m.appbar {
                _ if self.hides() => shape.edge_of(m.mon.monitor, thickness),
                Some(ab) => {
                    let wanted = ab.query(shape.side(), m.mon.monitor, thickness);
                    if Some(wanted) == m.band {
                        wanted
                    } else {
                        ab.reserve(shape.side(), m.mon.monitor, thickness)
                    }
                }
                None if self.explorer => shape.edge_of(m.mon.work, thickness),
                // Nothing manages appbars: the work area is ours to set, as in `reserve`.
                None => {
                    let full = m.mon.monitor;
                    let work = shape.rest_of(full, thickness);
                    let now = monitor::all()
                        .into_iter()
                        .map(|(x, _)| x)
                        .find(|x| x.monitor == full)
                        .map_or(m.mon.work, |x| x.work);
                    if now != work
                        && let Err(e) = crow_win32::workarea::set(work)
                    {
                        eprintln!("work area left as it is: {e}");
                    }
                    if !self.own_work.contains(&full) {
                        self.own_work.push(full);
                    }
                    shape.edge_of(full, thickness)
                }
            };
            (band, d)
        };
        let (band, d) = width;
        let rebuild = self.mirrors[i].band != Some(band) || self.mirrors[i].glass.is_none();
        if rebuild {
            let sigma = GLASS_BLUR * d as f32 / dpi::BASE_DPI as f32;
            let mon = self.mirrors[i].mon;
            self.mirrors[i].glass = if crow_render::glass::get().is_some() {
                None
            } else {
                let r = &self.dock.renderer;
                Glass::build(r, Some(""), mon, band, sigma, GLASS_SATURATION)
            };
            self.mirrors[i].glass_image = None;
        }
        self.mirrors[i].band = Some(band);
        self.place_mirror(i);
    }

    /// Sizes a mirror to the dock's current content and centers it in its band. Called
    /// whenever this dock is placed, so content that grows (a media card appearing, a new app)
    /// never draws past a mirror's edge.
    fn place_mirror(&mut self, i: usize) {
        let Some(m) = self.mirrors.get(i) else { return };
        let Some(band) = m.band else { return };
        let d = self.shape.dpi(m.window.win().dpi());
        let l = self
            .dock
            .layout(self.shape.room(band, d).other(), self.hdr_on(Some(m.mon)));
        let rect = self.shape.window(band, l.len, d);
        if m.rect != Some(rect) {
            m.window.win().place(rect, self.topmost);
            self.mirrors[i].rect = Some(rect);
        }
        self.place_mirror_drops(i, rect, &l, d);
    }

    /// Hides the dock on the monitor a fullscreen app (game, video) covers, and shows it again
    /// when the app leaves fullscreen or another one comes in front of it there. While the
    /// user works on another monitor, the dock stays out of the app's way.
    fn update_fullscreen(&mut self, win: Win) {
        if self.measure.as_ref().is_some_and(|m| m.full) {
            return; // it stays as `measure` made it
        }
        let fg = crow_win32::hwnd::foreground();
        self.watch_foreground(win, fg);
        let on = |h: Hwnd| monitor::fullscreen_monitor(h).map(|m| m.monitor);
        let front = fg.and_then(|h| Some((h, on(h)?)));
        // Only an app's window takes a monitor over; the desktop or a menu does not.
        let here = fg
            .filter(|h| {
                crow_win32::toplevel::eligibility(*h) == crow_win32::toplevel::Eligibility::Listed
            })
            .and_then(monitor::of_window)
            .map(|m| m.monitor);
        let now: Vec<(Hwnd, PxRect)> = self
            .fullscreen
            .iter()
            .copied()
            .filter(|&(h, r)| Some(r) != here && on(h) == Some(r))
            .chain(front)
            .collect();
        if let Some(k) = &self.win_key {
            k.set_fullscreen(front.is_some_and(|(h, _)| shortcuts::may_be_game(h)));
        }
        if now == self.fullscreen {
            return;
        }
        if debug() {
            eprintln!(
                "fullscreen: {now:?} (foreground class {:?}, {:?}, title {:?})",
                fg.map(|h| h.class_name()),
                fg.and_then(|h| h.process_id())
                    .and_then(|p| crow_win32::process::image_path(p).ok()),
                fg.map(|h| h.title()),
            );
        }
        self.fullscreen = now;
        self.apply_fullscreen(win);
        self.check_plan();
    }

    /// Follows the window in front, to hear that it goes fullscreen while it stays there
    /// (a video, F11, a game that changes its window). With Explorer, the appbar hears it.
    fn watch_foreground(&mut self, win: Win, fg: Option<Hwnd>) {
        let fg = fg.filter(|_| !self.explorer || self.hides());
        if fg == self.cover_watch.as_ref().map(|(h, _)| *h) {
            return;
        }
        self.cover_watch = None; // before the next one starts
        self.cover_watch = fg.and_then(|h| {
            winevent::CoverWatch::start(h, win, COVERED)
                .ok()
                .map(|w| (h, w))
        });
    }

    fn apply_fullscreen(&mut self, win: Win) {
        let main_hidden = self.is_away(0);
        if !main_hidden && self.stale {
            self.stale = false;
            self.render(win, Part::All); // it shows as it is now, not as it was
        }
        self.show_docks(win);
        if main_hidden {
            self.hide_preview(win);
            self.stop_peek(win);
            if let Some(t) = self.tooltip.as_mut() {
                t.hide();
            }
        }
        self.request_frame(win);
    }

    /// Handles a mirror's forwarded message as if it happened on that monitor: its rectangle
    /// and band stand in for this dock's while the handler runs.
    fn on_mirror_input(&mut self, win: Win, wparam: usize, lparam: isize) {
        let (i, m) = mirror::decode(wparam, lparam);
        if i >= self.mirrors.len() {
            return;
        }
        match m.id {
            mirror::APPBAR => {
                match appbar::decode(&Msg {
                    id: NOTIFY_APPBAR,
                    ..m
                }) {
                    Notification::PosChanged => {
                        self.reserve_mirror(i);
                        self.request_frame(win);
                    }
                    Notification::FullScreen(_) => self.update_fullscreen(win),
                    _ => {}
                }
                return;
            }
            WM_ACTIVATE => {
                if let Some(ab) = &self.mirrors[i].appbar {
                    ab.activate();
                }
                return;
            }
            WM_WINDOWPOSCHANGED => {
                if let Some(ab) = &self.mirrors[i].appbar {
                    ab.window_pos_changed();
                }
                return;
            }
            _ => {}
        }
        self.on_dock(Some(i), |app| {
            let _ = app.on_message(win, m);
        });
    }

    /// Does something for the dock of this number on another display (`None`: the main one),
    /// so what opens opens there. `f` must not place the docks: `rect` and `band` are the
    /// other dock's meanwhile.
    pub(crate) fn on_dock(&mut self, mirror: Option<usize>, f: impl FnOnce(&mut Self)) {
        let Some(i) = mirror.filter(|i| *i < self.mirrors.len() && self.input_from.is_none())
        else {
            return f(self);
        };
        std::mem::swap(&mut self.rect, &mut self.mirrors[i].rect);
        std::mem::swap(&mut self.band, &mut self.mirrors[i].band);
        self.input_from = Some(i);
        f(self);
        self.input_from = None;
        if i < self.mirrors.len() {
            std::mem::swap(&mut self.rect, &mut self.mirrors[i].rect);
            std::mem::swap(&mut self.band, &mut self.mirrors[i].band);
        }
    }

    /// Finds out, on a thread, whether the wallpaper is another one than what was known last
    /// ([`Glass::build`] goes by that), or has it taken anew because it is.
    fn check_wallpaper(&self, win: Win, changed: bool) {
        use crow_win32::wallpaper;
        let displays: Vec<PxRect> = monitor::all().iter().map(|(m, _)| m.monitor).collect();
        let look = move || {
            let _com = crow_win32::com::init_sta();
            let mut other = changed;
            for m in displays {
                let before = wallpaper::known(m);
                let now = wallpaper::for_monitor(m);
                other |= now.is_ok_and(|w| before != Some(w));
            }
            if other {
                win.post(WALLPAPER_FOUND, 0, 0);
            }
        };
        let _ = std::thread::Builder::new()
            .name("wallpaper".into())
            .spawn(look);
    }

    fn rebuild_glass(&mut self, mon: MonitorRects, band: PxRect, d: u32) {
        self.glass_image = None;
        if crow_render::glass::get().is_some() {
            self.glass = None; // Aero-glass shows what is really behind
            return;
        }
        let sigma = GLASS_BLUR * d as f32 / dpi::BASE_DPI as f32;
        let r = &self.dock.renderer;
        self.glass = Glass::build(r, Some(""), mon, band, sigma, GLASS_SATURATION);
    }

    fn layout(&self, win: Win) -> Layout {
        let room = self
            .band
            .map_or(layout::Room::default(), |b| self.shape.room(b, self.d(win)));
        let room = match self.input_from {
            Some(_) => room.other(),
            None => room,
        };
        self.dock.layout(room, self.hdr_on(self.input_mon()))
    }

    /// The HDR state of `mon`, when it supports HDR.
    fn hdr_of(&self, mon: Option<MonitorRects>) -> Option<crow_win32::display::Hdr> {
        let m = mon?.monitor;
        self.hdr
            .iter()
            .find(|(at, h)| *at == (m.left, m.top) && h.supported)
            .map(|(_, h)| *h)
    }

    /// Whether HDR is on for `mon`; `None` when it has no HDR (the switch is left out).
    fn hdr_on(&self, mon: Option<MonitorRects>) -> Option<bool> {
        self.hdr_of(mon).map(|h| h.enabled)
    }

    /// The monitor of the dock the current input is for: a mirror's while its forwarded
    /// message is handled, else the main dock's.
    fn input_mon(&self) -> Option<MonitorRects> {
        match self.input_from {
            Some(i) => self.mirrors.get(i).map(|m| m.mon),
            None => self.mon,
        }
    }

    /// Turns HDR on or off for the monitor of the dock that was clicked, then lays every dock
    /// out again (the switch's state, and a mode change can move the work area).
    fn toggle_hdr(&mut self, win: Win) {
        let Some(h) = self.hdr_of(self.input_mon()) else {
            return;
        };
        if let Err(e) = crow_win32::display::set_hdr(&h, !h.enabled) {
            eprintln!(
                "could not turn HDR {}: {e}",
                if h.enabled { "off" } else { "on" }
            );
        }
        self.hdr = crow_win32::display::hdr_at_positions();
        self.tip_for = None;
        win.post(RELAYOUT, 0, 0);
    }

    /// Sizes the dock to its content and centers it in the band.
    fn place(&mut self, win: Win) {
        let Some(band) = self.band else { return };
        let d = self.d(win);
        let rect = self.shape.window(band, self.layout(win).len, d);
        win.place(rect, self.topmost);
        self.rect = Some(rect);
        self.place_drops(win);
        for i in 0..self.mirrors.len() {
            self.place_mirror(i);
        }
        self.request_frame(win);
    }

    /// A fullscreen app covers the monitor, which hides the dock there.
    fn is_covered(&self, monitor: Option<PxRect>) -> bool {
        self.fullscreen.iter().any(|(_, r)| Some(*r) == monitor)
    }

    /// Draws the docks: all of them, or only their PC cards (`pc`), but not one that a
    /// fullscreen app hides.
    fn render(&mut self, win: Win, part: Part) {
        let Some(rect) = self.rect else { return };
        let d = self.d(win);
        let shape = self.shape;
        let origin = shape.origin();
        let hidden = self.is_away(0);
        let away: Vec<bool> = (0..self.mirrors.len())
            .map(|i| self.is_away(i + 1))
            .collect();
        self.stale |= hidden;
        if self.glass_image.as_ref().map(|(r, _)| *r) != Some(rect)
            && let Some(g) = &self.glass
        {
            let img = g.image(&self.dock.renderer, rect, d);
            self.glass_image = img.map(|img| (rect, img));
        }
        let l = self.layout(win);
        let mirror_hdr: Vec<Option<bool>> = self
            .mirrors
            .iter()
            .map(|m| self.hdr_on(Some(m.mon)))
            .collect();
        // A dragged tile's shadow reaches over the others.
        let part = if self.dock.lifted.is_some() {
            Part::All
        } else {
            part
        };
        let App {
            dock,
            surface,
            glass_image,
            ..
        } = self;
        let Some(surface) = surface.as_mut() else {
            return;
        };
        let glass = glass_image.as_ref().map(|(_, img)| img);
        // The hover and the press show only on the dock under the cursor.
        let (hover, pressed) = (dock.hover, dock.pressed);
        if self.hover_on.is_some() {
            dock.hover = None;
            dock.pressed = None;
        }
        let result = match part.of(&l) {
            _ if hidden => Ok(Frame::Empty),
            None => surface.draw(&dock.renderer, rect, d, |c| {
                dock.draw(c, shape, &l, glass, None);
            }),
            Some(card) if card.w <= 0.0 => Ok(Frame::Empty), // not on this dock
            Some(card) => surface.draw_part(rect, d, card.offset(origin.0, origin.1), |c| {
                dock.draw(c, shape, &l, glass, Some(card.inset(-1.0, -1.0)));
            }),
        };
        let mut mirror_lost = false;
        for (i, m) in self.mirrors.iter_mut().enumerate() {
            let Some(mrect) = m.rect else { continue };
            if away[i] {
                continue;
            }
            let md = shape.dpi(m.window.win().dpi());
            if m.glass_image.as_ref().map(|(r, _)| *r) != Some(mrect)
                && let Some(g) = &m.glass
            {
                let img = g.image(&dock.renderer, mrect, md);
                m.glass_image = img.map(|img| (mrect, img));
            }
            let here = self.hover_on == Some(i);
            dock.hover = if here { hover } else { None };
            dock.pressed = if here { pressed } else { None };
            let ml = dock.layout(
                m.band
                    .map_or(layout::Room::default(), |b| shape.room(b, md).other()),
                mirror_hdr.get(i).copied().flatten(),
            );
            let g = m.glass_image.as_ref().map(|(_, img)| img);
            let drawn = match part.of(&ml) {
                None => m.surface.draw(&dock.renderer, mrect, md, |c| {
                    dock.draw(c, shape, &ml, g, None);
                }),
                Some(card) if card.w <= 0.0 => continue,
                Some(card) => {
                    let part = card.offset(origin.0, origin.1);
                    m.surface.draw_part(mrect, md, part, |c| {
                        dock.draw(c, shape, &ml, g, Some(card.inset(-1.0, -1.0)));
                    })
                }
            };
            match drawn {
                Ok(Frame::DeviceLost) => {
                    mirror_lost = true;
                    m.glass_image = None;
                }
                Ok(_) => {}
                Err(e) => eprintln!("mirror draw failed: {e}"),
            }
        }
        dock.hover = hover;
        dock.pressed = pressed;
        if part == Part::Pc {
            // Nothing else is happening, and this won't again for two seconds.
            crow_render::rest();
        }
        if debug() {
            eprintln!("frame: {result:?} {rect:?} dpi {d}");
        }
        if let Some(m) = &mut self.measure {
            m.frame();
        }
        match result {
            Ok(Frame::DeviceLost) => {
                self.glass_image = None;
                self.request_frame(win);
            }
            Ok(_) if mirror_lost => self.request_frame(win),
            Ok(_) => {}
            Err(e) => eprintln!("draw failed: {e}"),
        }
    }

    fn update_tooltip(&mut self, win: Win) {
        let hit = self.dock.hover.filter(|_| {
            self.settings.tooltips && self.dock.pressed.is_none() && self.preview_for.is_none()
        });
        if hit == self.tip_for {
            return;
        }
        self.tip_for = hit;
        let hdr = self.hdr_on(self.input_mon());
        let spot = hit.and_then(|h| self.spot_of(win, h));
        let Some(tip) = self.tooltip.as_mut() else {
            return;
        };
        let text = hit.and_then(|h| match h {
            Hit::Hdr => hdr.map(Dock::hdr_tooltip),
            _ => self.dock.tooltip_text(h),
        });
        let (Some(spot), Some(text)) = (spot, text) else {
            tip.hide();
            return;
        };
        let on = match self.input_from {
            Some(i) => self.mirrors.get(i).map_or(win, |m| m.window.win()),
            None => win,
        };
        let d = on.dpi();
        let (w, h) = self.dock.tooltip_size(&text);
        let trect = spot.window(
            dpi::to_px(w + 2.0 * TIP_MARGIN, d),
            dpi::to_px(h + 2.0 * TIP_MARGIN, d),
            dpi::to_px(TIP_MARGIN, d),
        );
        let dock = &self.dock;
        let r = tip.surface.draw(&dock.renderer, trect, d, |c| {
            dock.draw_tooltip(c, &text, Rect::new(TIP_MARGIN, TIP_MARGIN, w, h));
        });
        if let Err(e) = r {
            eprintln!("tooltip draw failed: {e}");
        }
        if !tip.visible {
            tip.window.win().set_visible(true);
            tip.visible = true;
        }
    }

    /// The next second, when the clock shows them. While no dock can be seen (a game fills
    /// the screen, the dock hides) nobody sees them go: the timer rests until one is back.
    fn tick(&mut self, win: Win) {
        let (cal, ms) = Calendar::now(true, &self.dock.bar);
        self.seconds_resting = !self.dock_seen();
        if !self.seconds_resting {
            win.set_timer(TIMER_SECOND, ms + 5);
        }
        let same_width = cal.time.len() == self.dock.cal.time.len();
        if cal.month_day == self.dock.cal.month_day && same_width {
            self.dock.cal = cal;
            if !self.frame_pending && !self.clock_frame_pending {
                self.clock_frame_pending = true;
                win.post(FRAME, 2, 0);
            }
        } else {
            self.update_clock(win);
        }
    }

    /// Whether a dock is on the screen.
    pub(crate) fn dock_seen(&self) -> bool {
        (0..=self.mirrors.len()).any(|n| !self.is_away(n))
    }

    /// A dock may be seen again: what rested while none was goes on.
    pub(crate) fn docks_back(&mut self, win: Win) {
        if !self.dock_seen() {
            return;
        }
        if self.seconds_resting && self.dock.seconds {
            self.tick(win);
        }
        self.numbers_back(win);
        self.marks_back(win);
    }

    /// Starts or stops the seconds.
    fn apply_seconds(&mut self, win: Win) {
        self.dock.seconds = self.settings.shows_seconds();
        if self.dock.seconds {
            self.tick(win);
        } else {
            win.kill_timer(TIMER_SECOND);
        }
    }

    fn update_clock(&mut self, win: Win) {
        let (cal, mut ms) = Calendar::now(self.dock.seconds, &self.dock.bar);
        if self.dock.seconds {
            ms = crow_win32::clock::now().ms_until_next_minute();
        }
        if cal != self.dock.cal {
            let width_may_change = cal.weekday != self.dock.cal.weekday
                || cal.month_day != self.dock.cal.month_day
                || cal.time.len() != self.dock.cal.time.len()
                || cal.date != self.dock.cal.date;
            self.dock.cal = cal;
            if width_may_change {
                self.place(win);
            } else {
                self.request_frame(win);
            }
        }
        self.check_night(win);
        self.minute_passed(win);
        self.look_at_alarms(win);
        self.remember_desktop();
        self.check_space(win);
        // One-shot, re-armed each minute: the only periodic wake-up in the dock.
        win.kill_timer(TIMER_CLOCK);
        win.set_timer(TIMER_CLOCK, ms + 20);
    }

    /// Win+Left/Right/Up/Down on the window in front, as Explorer does: a half of the screen,
    /// then the next monitor's facing half; the other arrow from a half puts it back; Up
    /// maximizes; Down restores a maximized or snapped window, or minimizes.
    fn snap(&mut self, a: crow_win32::winkey::Action) {
        use crow_win32::winkey::Action;
        use snap::Side;
        // It was minimized with Win+Down just now: the other way brings it back.
        if let Some((w, at)) = self.snap_minimized.take()
            && a == Action::SnapUp
            && w.is_minimized()
            && at.elapsed() < SNAP_BACK
        {
            w.activate();
            return;
        }
        let Some(h) = self.dock.list.foreground.filter(|_| self.settings.snap) else {
            return;
        };
        if !self.dock.list.entries.iter().any(|e| e.hwnd == h) || h.is_minimized() || h.is_hung() {
            return;
        }
        let (Some(mon), Some(window)) = (monitor::of_window(h), h.rect()) else {
            return;
        };
        // Nothing that can't have another size, as a dialog.
        let possible = match a {
            Action::SnapUp => h.can_maximize(),
            Action::SnapDown => true,
            _ => h.can_resize(),
        };
        if !possible || self.snap_quarter(h, a, mon.work) {
            return;
        }
        let mut frame = crow_win32::dwm::frame_bounds(h).unwrap_or(window);
        if h.is_maximized() {
            frame = snap::unmaximized(window, frame);
        }
        let current = if h.is_maximized() {
            None
        } else {
            snap::snapped(frame, mon.work)
        };
        self.snap_restore.retain(|w, _| w.is_window());
        let put = self.was_put_at(h, frame) && self.snap_restore.contains_key(&h);
        match a {
            Action::SnapLeft | Action::SnapRight => {
                let side = if a == Action::SnapLeft {
                    Side::Left
                } else {
                    Side::Right
                };
                let (work, side) = if current == Some(side) {
                    let monitors: Vec<PxRect> =
                        monitor::all().into_iter().map(|(m, _)| m.monitor).collect();
                    match snap::neighbour(&monitors, mon.monitor, side)
                        .and_then(|m| monitor::containing(m.left + 1, m.top + 1))
                    {
                        Some(next) => (next.work, side.opposite()),
                        None => return,
                    }
                } else if current == Some(side.opposite()) {
                    // From the other half: back to where it was.
                    if let Some(r) = self.snap_restore.remove(&h) {
                        h.move_to(r);
                    }
                    return;
                } else {
                    (mon.work, side)
                };
                let before = match h.is_maximized() {
                    true => h.restored_rect().map(|r| r.0),
                    // Of one in a corner, it is known already.
                    false => (current.is_none() && !put).then_some(window),
                };
                if let Some(r) = before {
                    self.snap_restore.insert(h, r);
                }
                if h.is_maximized() {
                    h.restore();
                }
                h.move_to(snap::outer(snap::half(work, side), window, frame));
                let zone = match side {
                    Side::Left => drag_snap::Zone::Left,
                    Side::Right => drag_snap::Zone::Right,
                };
                self.snapped_to(h, zone, work, Vec::new());
            }
            Action::SnapUp => h.maximize(),
            Action::SnapDown => {
                if h.is_maximized() {
                    h.restore();
                } else if (current.is_some() || put)
                    && let Some(r) = self.snap_restore.remove(&h)
                {
                    h.move_to(r);
                } else {
                    h.minimize();
                    self.snap_minimized = Some((h, std::time::Instant::now()));
                }
            }
            _ => {}
        }
    }

    /// Win+Shift+Left and Right without Explorer: the window in front goes to the display on
    /// that side (or, past the last one, the farthest on the other side), keeping its place,
    /// its half, or staying maximized.
    fn move_to_display(&mut self, side: snap::Side) {
        let Some(h) = self.dock.list.foreground else {
            return;
        };
        if !self.dock.list.entries.iter().any(|e| e.hwnd == h) || h.is_minimized() || h.is_hung() {
            return;
        }
        let (Some(mon), Some(window)) = (monitor::of_window(h), h.rect()) else {
            return;
        };
        let all: Vec<monitor::MonitorRects> = monitor::all().into_iter().map(|(m, _)| m).collect();
        let rects: Vec<PxRect> = all.iter().map(|m| m.monitor).collect();
        let next = snap::neighbour(&rects, mon.monitor, side).or_else(|| {
            let mut last = mon.monitor;
            while let Some(m) = snap::neighbour(&rects, last, side.opposite()) {
                last = m;
            }
            (last != mon.monitor).then_some(last)
        });
        let Some(next) = all.iter().find(|m| Some(m.monitor) == next) else {
            return;
        };
        let maximized = h.is_maximized();
        if maximized {
            h.restore();
            // Any place there: it is maximized again at once.
            h.move_to(next.work);
            h.maximize();
            return;
        }
        let frame = crow_win32::dwm::frame_bounds(h).unwrap_or(window);
        let target = match snap::snapped(frame, mon.work) {
            Some(half) => snap::half(next.work, half),
            None => snap::carried(frame, mon.work, next.work),
        };
        self.snap_restore.remove(&h);
        h.move_to(snap::outer(target, window, frame));
    }

    /// Win+Home: minimizes every window but the one in front, or brings them back.
    fn only_this(&mut self) {
        let front = self.dock.list.foreground;
        if let Some(h) = front.filter(|h| self.dock.list.entries.iter().any(|e| e.hwnd == *h)) {
            self.only(h);
        }
    }

    /// What a click on a part of the dock does.
    fn press(&mut self, win: Win, hit: Hit) {
        match hit {
            // Shift+click: another window of the app, as on the Windows taskbar; with Ctrl
            // as well, as an administrator.
            Hit::App(i) if msg::key_down(VK_SHIFT) && msg::key_down(VK_CONTROL) => {
                self.as_admin(i);
            }
            Hit::App(i) if msg::key_down(VK_SHIFT) => self.new_window(i),
            Hit::App(i) if self.open_folder(win, i) => {}
            Hit::App(i) => self.dock.click_app(i),
            Hit::More => self.more_menu(win),
            Hit::Start => self.toggle_start(win),
            Hit::Tray => self.open_tray_panel(win),
            Hit::TrayIcon(i) => self.click_tray_icon(i, Click::Left, None),
            Hit::Pc => self.toggle_monitor(win),
            Hit::Language => self.language_menu(win),
            Hit::Network | Hit::Volume => self.toggle_quick(win),
            Hit::Date | Hit::Clock => self.toggle_calendar(win),
            Hit::Hdr => self.toggle_hdr(win),
            Hit::Desktop => {
                self.stop_peek(win);
                self.show_desktop();
            }
            Hit::Media => {
                if let Some(m) = &self.media {
                    m.toggle();
                }
            }
            more => {
                self.click_more(win, more);
            }
        }
    }

    /// What the right button does there.
    fn press_right(&mut self, win: Win, hit: Hit) {
        match hit {
            Hit::Start => self.winx_menu(win),
            // Shift: the window's own menu, as on the Windows taskbar.
            Hit::App(i) if msg::key_down(VK_SHIFT) && self.window_menu_of_app(win, i) => {}
            Hit::App(i) => self.jump_list(win, i),
            Hit::TrayIcon(i) => self.click_tray_icon(i, Click::Right, None),
            Hit::Clock => self.clock_menu(win),
            hit => {
                if let Some(r) = self.layout(win).rect_of(hit) {
                    self.dock_menu(win, (r.x + r.w / 2.0, r.y + r.h / 2.0));
                }
            }
        }
    }

    /// Starts another instance of app `i` (its executable), if it has one.
    fn new_window(&self, i: usize) {
        if let Some(p) = self.dock.apps.items.get(i).and_then(|a| a.path.as_ref())
            && let Err(e) = crate::opening::open(p)
        {
            failed(p, &e);
        }
    }

    /// The pointer in bar DIPs.
    fn point_dips(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = self.d(win);
        let (ox, oy) = self.shape.origin();
        (dpi::to_dips(x, d) - ox, dpi::to_dips(y, d) - oy)
    }

    /// Mouse moved with the button down: starts dragging the pressed app tile past a small
    /// threshold, then moves it to the tile under the pointer (the others make way at once).
    /// Returns whether a drag is going on (the move is then the drag's, not a hover).
    fn drag_to(&mut self, win: Win, m: &Msg) -> bool {
        const THRESHOLD: f32 = 6.0;
        let (x, y) = self.point_dips(win, m);
        let upright = self.shape.upright();
        let x = if upright { y } else { x }; // along the dock
        let Some(d) = self.drag.as_mut() else {
            return false;
        };
        if !d.active {
            let (index, from) = (d.index, d.from);
            let far = (x - d.start_x).abs() >= THRESHOLD;
            if self.pulled_out(from, self.point_dips(win, m)) {
                self.drag = None;
                self.dock.pressed = None;
                self.jump_list(win, index);
                return true;
            }
            if !far {
                return false;
            }
            if let Some(d) = self.drag.as_mut() {
                d.active = true;
            }
            self.dock.pressed = None;
            self.dock.lifted = Some(index);
            self.hide_preview(win);
            if let Some(t) = self.tooltip.as_mut() {
                t.hide();
            }
        }
        let tiles = self.layout(win).apps;
        let Some(d) = self.drag.as_mut() else {
            return false;
        };
        let target = tiles
            .iter()
            .position(|r| x < if upright { r.bottom() } else { r.right() })
            .unwrap_or(tiles.len().saturating_sub(1));
        if let Some(pins) = self.dock.apps.move_item(d.index, target) {
            d.index = target;
            d.pins_changed |= pins;
            self.dock.lifted = Some(target);
        }
        self.request_frame(win);
        true
    }

    /// Ends a drag (button up or the pointer left): saves a changed pin order. Returns whether
    /// a drag was going on (so the release is not a click).
    fn end_drag(&mut self, win: Win) -> bool {
        let Some(d) = self.drag.take() else {
            return false;
        };
        if !d.active {
            return false;
        }
        self.dock.lifted = None;
        self.dock.pressed = None;
        if d.pins_changed {
            pins::save(&self.dock.apps.pins);
        }
        self.request_frame(win);
        true
    }

    fn hit(&self, win: Win, m: &Msg) -> Option<Hit> {
        let (x, y) = self.point_dips(win, m);
        self.layout(win).hit(x, y)
    }

    fn set_hover(&mut self, win: Win, hover: Option<Hit>) {
        if hover != self.dock.hover {
            self.dock.hover = hover;
            self.follow_desktop(win, hover == Some(Hit::Desktop));
            self.request_frame(win);
            self.update_preview(win);
        }
        self.update_tooltip(win);
    }

    /// The app under the cursor, if it has windows to preview.
    fn hovered_app_with_windows(&self) -> Option<usize> {
        match self.dock.hover {
            Some(Hit::App(i))
                if self
                    .dock
                    .apps
                    .items
                    .get(i)
                    .is_some_and(|a| !a.windows.is_empty()) =>
            {
                Some(i)
            }
            _ => None,
        }
    }

    fn update_preview(&mut self, win: Win) {
        if !self.settings.previews {
            self.hide_preview(win);
            return;
        }
        match self.hovered_app_with_windows() {
            Some(i) => {
                win.kill_timer(TIMER_PREVIEW_HIDE);
                let key = self.dock.apps.items[i].id();
                if self.preview_for.as_ref().is_some_and(|k| *k != key) {
                    self.show_preview(win, i); // already open: follow the cursor at once
                } else if self.preview_for.is_none() {
                    win.set_timer(TIMER_PREVIEW_SHOW, PREVIEW_DELAY_MS);
                }
            }
            None => {
                win.kill_timer(TIMER_PREVIEW_SHOW);
                if self.preview_for.is_some() && !self.preview_hovered {
                    win.set_timer(TIMER_PREVIEW_HIDE, PREVIEW_GRACE_MS);
                }
            }
        }
    }

    fn show_preview(&mut self, win: Win, i: usize) {
        let Some((w, _, mailbox)) = &self.preview else {
            return;
        };
        let Some(app) = self.dock.apps.items.get(i) else {
            return;
        };
        let Some(spot) = self.spot_of(win, Hit::App(i)) else {
            return;
        };
        let windows = app
            .windows
            .iter()
            .map(|h| {
                let title = self
                    .dock
                    .list
                    .entries
                    .iter()
                    .find(|e| e.hwnd == *h)
                    .map(|e| e.title.clone())
                    .unwrap_or_default();
                (*h, title, self.thumb_buttons(*h))
            })
            .collect();
        let media = self.dock.media.as_ref().filter(|m| plays(app, &m.source));
        *mailbox.borrow_mut() = Some(preview::Request {
            windows,
            spot,
            media: media.map(|m| m.playing),
            reply_to: win,
        });
        w.win().post(preview::SHOW, 0, 0);
        self.preview_for = Some(app.id());
        if let Some(t) = self.tooltip.as_mut() {
            t.hide();
        }
        self.tip_for = None;
    }

    fn hide_preview(&mut self, win: Win) {
        win.kill_timer(TIMER_PREVIEW_SHOW);
        win.kill_timer(TIMER_PREVIEW_HIDE);
        if self.preview_for.take().is_some()
            && let Some((w, _, _)) = &self.preview
        {
            w.win().post(preview::HIDE, 0, 0);
        }
        self.preview_hovered = false;
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        if let Some(r) = &mut self.measure
            && m.id == WM_TIMER
            && m.wparam != measure::TIMER
        {
            r.woke += 1;
        }
        match m.id {
            WM_CREATE => {
                self.on_create(win);
                self.watch_what_is_plugged(win);
                self.watch_batteries(win);
                Some(0)
            }
            RELAYOUT | WM_DISPLAYCHANGE | WM_DPICHANGED => {
                if m.id == WM_DPICHANGED {
                    self.refresh_apps(win);
                    self.glass = None;
                }
                // Windows put the minimized windows back on the displays it has now.
                win.set_timer(TIMER_PARK, 10 * PARK_MS);
                if m.id == WM_DISPLAYCHANGE {
                    self.displays_changed(win);
                }
                // A display that changed mode forgot its colors.
                if m.id == WM_DISPLAYCHANGE
                    && (self.night > 0.0 || crow_win32::nightlight::corrects())
                {
                    crow_win32::nightlight::set(self.night);
                }
                self.reserve(win);
                self.update_fullscreen(win); // also of a game that changed the resolution
                // Debug builds only: open the previews of app N at startup, to check them
                // without moving the user's cursor.
                #[cfg(debug_assertions)]
                if m.id == RELAYOUT
                    && let Some(i) = std::env::var("CROWSHELL_DEMO_PREVIEW")
                        .ok()
                        .and_then(|v| v.parse::<usize>().ok())
                {
                    self.show_preview(win, i);
                }
                Some(0)
            }
            FRAME if m.wparam == 3 => {
                self.draw_tiles(win);
                Some(0)
            }
            FRAME if m.wparam == 2 => {
                self.clock_frame_pending = false;
                if !self.frame_pending {
                    self.render(win, Part::Clock);
                }
                Some(0)
            }
            FRAME if m.wparam == 1 => {
                self.pc_frame_pending = false;
                // A whole frame that was asked for since will follow.
                if !self.frame_pending {
                    self.render(win, Part::Pc);
                }
                Some(0)
            }
            FRAME => {
                self.frame_pending = false;
                let first = !self.later && self.rect.is_some();
                if first {
                    self.hear_early();
                }
                self.render(win, Part::All);
                if first {
                    win.post(LATER, 0, 0);
                }
                Some(0)
            }
            LATER => {
                self.start_later(win, m.wparam);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_LATER => {
                self.start_later(win, 0);
                Some(0)
            }
            FAR_ICON => {
                while let Ok((key, b, px)) = self.far_icons.1.try_recv() {
                    self.dock.far_icon(&key, b, px);
                }
                self.request_frame(win);
                Some(0)
            }
            WALLPAPER_FOUND => {
                if let Some((w, _)) = &self.launcher {
                    w.win().post(launcher::WALLPAPER, 0, 0);
                }
                if let (Some(mon), Some(band)) = (self.mon, self.band) {
                    self.rebuild_glass(mon, band, self.d(win));
                    for m in &mut self.mirrors {
                        m.glass = None;
                    }
                    for i in 0..self.mirrors.len() {
                        self.reserve_mirror(i);
                    }
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ()); // layered: contents come from UpdateLayeredWindow
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            NOTIFY_APPBAR => {
                if debug() {
                    eprintln!("appbar: {:?}", appbar::decode(&m));
                }
                match appbar::decode(&m) {
                    Notification::PosChanged => self.reserve(win),
                    Notification::FullScreen(open) => {
                        self.topmost = !open;
                        self.update_fullscreen(win);
                        self.place(win);
                    }
                    Notification::StateChange | Notification::Other => {}
                }
                Some(0)
            }
            WM_ACTIVATE => {
                if let Some(ab) = &self.appbar {
                    ab.activate();
                }
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.keys_gone(win);
                }
                None
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if self.nav_key(win, &m) => Some(0),
            WM_WINDOWPOSCHANGED => {
                if let Some(ab) = &self.appbar {
                    ab.window_pos_changed();
                }
                None
            }
            id if id == self.settings_msg && id != 0 && self.measure.is_none() => {
                self.on_settings_changed(win);
                Some(0)
            }
            id if id == self.ping && id != 0 => Some(ALIVE),
            // The Quick Launch's Show desktop and Switch between windows.
            id if id == self.dock_does && id != 0 && self.measure.is_none() => {
                use crow_win32::shell::DockDoes;
                use crow_win32::winkey::Action;
                let a = match DockDoes::from_wparam(m.wparam) {
                    Some(DockDoes::ShowDesktop) => Some(Action::ShowDesktop),
                    Some(DockDoes::Switch) => Some(Action::TaskView),
                    None => None,
                };
                if let Some(a) = a {
                    win.post(NOTIFY_WINKEY, a.to_wparam(), 0);
                }
                Some(0)
            }
            id if id == updates::found_message() && id != 0 => {
                self.tell_of_update(win);
                Some(0)
            }
            id if id == self.forget_copies && id != 0 => {
                self.clip.borrow_mut().clear();
                Some(0)
            }
            // Alt+F4 on the dock is no way to quit it: the PC is meant, as on the desktop.
            WM_SYSCOMMAND if m.wparam & 0xFFF0 == SC_CLOSE => {
                if let Err(e) = open_companion_args("crowshell-files.exe --shut-down", "") {
                    eprintln!("what to do isn't asked: {e}");
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_CLOSE => {
                // Once; `explorer_came` says when it is closed again.
                win.kill_timer(TIMER_CLOSE);
                if self.settings.without_explorer
                    && crow_win32::taskbar::primary().is_some()
                    && let Err(e) = crow_win32::taskbar::close_explorer()
                {
                    eprintln!("Explorer stays: {e}");
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_SERVICES => {
                win.kill_timer(TIMER_SERVICES);
                self.ask_services_again(win);
                Some(0)
            }
            WM_TIMER if m.wparam == measure::TIMER => {
                measure::step(self, win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_EXPLORER => {
                if own_desktop() {
                    return Some(0); // not yet
                }
                win.kill_timer(TIMER_EXPLORER);
                if let Err(e) = crow_win32::shell::start_explorer() {
                    eprintln!("could not start Explorer: {e}");
                    self.calling_explorer = false;
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_GADGETS => {
                win.kill_timer(TIMER_GADGETS);
                // Windows plays it only where Explorer is the shell.
                let just = crow_win32::session::signed_in_for()
                    .is_some_and(|d| d < std::time::Duration::from_secs(60));
                if self.settings.sound_sign_in && just && !self.explorer {
                    crow_win32::soundscheme::play_event(crow_win32::soundscheme::SIGN_IN);
                }
                // It ends by itself when there are none, or when it runs already.
                let any = std::env::var_os("LOCALAPPDATA").is_some_and(|d| {
                    std::path::Path::new(&d)
                        .join(r"CrowShell\gadgets.ini")
                        .is_file()
                });
                if any
                    && let Some(exe) = companion_path("crowshell-gadgets.exe")
                    && let Err(e) = crow_win32::shell::run(&exe, "")
                {
                    eprintln!("gadgets not started: {e}");
                }
                // The sticky notes that were on the screen.
                let any = std::env::var_os("LOCALAPPDATA").is_some_and(|d| {
                    std::path::Path::new(&d)
                        .join(r"CrowShell\notes.ini")
                        .is_file()
                });
                if any
                    && let Some(exe) = companion_path("crowshell-notes.exe")
                    && let Err(e) = crow_win32::shell::run(&exe, "--start")
                {
                    eprintln!("notes not started: {e}");
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PARK => {
                win.kill_timer(TIMER_PARK);
                if !self.explorer && self.measure.is_none() {
                    crow_win32::taskbar::park_minimized_windows();
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_WALLPAPER => {
                // The first came sooner, maybe, than the next ones do.
                let mut ms = self.settings.wallpaper_seconds.saturating_mul(1000);
                if self.topmost {
                    rotate::step(&self.settings);
                } else {
                    // Not under a fullscreen app, but not in a day, either.
                    ms = ms.min(5 * 60_000);
                }
                win.set_timer(TIMER_WALLPAPER, ms);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_AWAIT => {
                win.kill_timer(TIMER_AWAIT);
                if std::mem::take(&mut self.awaiting) {
                    self.on_shell_changed(win);
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_SHELL => {
                self.on_shell_changed(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_NIGHT => {
                self.fade_night(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_DRAG => {
                match &mut self.window_drag {
                    // It went while it was dragged: nobody tells of the drag's end.
                    Some(d) if !d.hwnd.is_window() => self.window_drag = None,
                    Some(d) => {
                        let h = d.hwnd;
                        if d.follow() {
                            self.shake(h);
                        }
                    }
                    None => win.kill_timer(TIMER_DRAG),
                }
                Some(0)
            }
            PINS_CHANGED => {
                self.dock.apps.pins = pins::load();
                self.dock.look_for_icons();
                self.refresh_apps(win);
                self.place(win);
                Some(0)
            }
            run_box::CLOSED => {
                self.run_box = None; // it is not wanted often
                Some(0)
            }
            classic::RUN => {
                self.toggle_run(win);
                Some(0)
            }
            // The launcher, then what it is to look for, a character at a time.
            classic::SEARCH_FILES if m.lparam == 0 => {
                self.toggle_launcher(win);
                Some(0)
            }
            classic::SEARCH_FILES => {
                if let Some((w, _)) = &self.launcher {
                    w.win().post(WM_CHAR, m.wparam, 0);
                }
                Some(0)
            }
            quick::DROP => {
                self.on_drop(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_SECOND => {
                win.kill_timer(TIMER_SECOND);
                self.tick(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_HOLD => {
                self.held(win);
                Some(0)
            }
            jump::READY => {
                self.open_jump_list(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_JUMP => {
                self.open_jump_list(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_DESKTOP => {
                win.kill_timer(TIMER_DESKTOP);
                if self.dock.hover == Some(Hit::Desktop) {
                    self.peek_desktop(win);
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_HIDE => {
                self.tuck(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_SLIDE => {
                self.slide_step(win);
                Some(0)
            }
            autohide::TOUCHED => {
                self.reveal(win, m.wparam);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PEEK => {
                self.fade_peek(win);
                Some(0)
            }
            preview::PEEK => {
                match Hwnd::from_param(m.wparam) {
                    Some(h) => self.start_peek(win, Some(h)),
                    None => self.stop_peek(win),
                }
                Some(0)
            }
            preview::CONTEXT => {
                if let Some(h) = Hwnd::from_param(m.wparam) {
                    self.window_menu(win, h);
                }
                Some(0)
            }
            preview::MEDIA_BUTTON => {
                if let Some(media) = &self.media {
                    match m.wparam {
                        0 => media.previous(),
                        1 => media.toggle(),
                        _ => media.next(),
                    }
                }
                Some(0)
            }
            flip::CLOSED => {
                self.flip_closed();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_BAND => {
                win.kill_timer(TIMER_BAND);
                self.check_band(win);
                Some(0)
            }
            id if id == self.taskbar_created && id != 0 && self.measure.is_none() => {
                self.on_shell_changed(win);
                Some(0)
            }
            WM_HOTKEY if self.trick_key(win, m.wparam) => Some(0),
            WM_HOTKEY if self.shortcut(win, m.wparam) => Some(0),
            WM_TIMER if m.wparam == TIMER_MARKS => {
                self.step_marks(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_LANGUAGE => {
                win.kill_timer(TIMER_LANGUAGE);
                self.refresh_language(win, true);
                Some(0)
            }
            preview::THUMB_BUTTON => {
                if let Some(h) = Hwnd::from_param(m.wparam) {
                    crow_win32::taskbarlist::press(h, m.lparam as u32);
                }
                Some(0)
            }
            WM_HOTKEY if self.multitask_key(win, m.wparam) => Some(0),
            WM_HOTKEY if self.snapping_key(win, m.wparam) => Some(0),
            _ if self.multitask_message(win, &m) || self.snapping_message(win, &m) => Some(0),
            WM_TIMER if m.wparam == snapping::TIMER_PLACES => {
                self.displays_settled(win);
                Some(0)
            }
            WM_TIMER if m.wparam == multitask::TIMER_SETTLE => {
                self.settle_desktops(win);
                Some(0)
            }
            WM_HOTKEY if self.shortcut_key(m.wparam) => Some(0),
            WM_HOTKEY if m.wparam == HOTKEY_RESTORE as usize => {
                // WM_DESTROY restores the stock taskbar. Without Explorer there is none: the
                // dock would go and leave nothing.
                if crow_win32::taskbar::primary().is_some() {
                    win.close();
                }
                Some(0)
            }
            NOTIFY_NETWORK => {
                self.look_for_adapters();
                let now = crow_win32::network::current();
                if now != self.dock.network {
                    self.dock.network = now;
                    self.request_frame(win);
                }
                Some(0)
            }
            NOTIFY_MEDIA => {
                crow_win32::winkey::set_media(self.media.as_ref().is_some_and(|m| m.any()));
                let now = self.media.as_ref().and_then(|m| m.current());
                if now != self.dock.media {
                    // The media card can appear, go or change width: size every dock to it.
                    let len = self.layout(win).len;
                    self.dock.media = now;
                    if self.layout(win).len != len {
                        self.place(win);
                    } else {
                        self.request_frame(win);
                    }
                    if self.dock.hover == Some(Hit::Media) {
                        self.tip_for = None;
                        self.update_tooltip(win);
                    }
                }
                Some(0)
            }
            NOTIFY_AUDIO => {
                if let Some(a) = self.audio.as_mut() {
                    if m.wparam == crow_win32::audio::DEVICE_CHANGED {
                        a.rebind();
                    }
                    let v = a.get();
                    if v != self.dock.volume {
                        self.dock.volume = v;
                        self.request_frame(win);
                        if self.dock.hover == Some(Hit::Volume) {
                            self.tip_for = None;
                            self.update_tooltip(win);
                        }
                    }
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                // Wheel coordinates are screen coordinates.
                let (sx, sy) = m.point();
                if let Some(rect) = self.rect {
                    let d = self.d(win);
                    let (ox, oy) = self.shape.origin();
                    let x = dpi::to_dips(sx - rect.left, d) - ox;
                    let y = dpi::to_dips(sy - rect.top, d) - oy;
                    if self.layout(win).hit(x, y) == Some(Hit::Volume)
                        && let (Some(a), Some((level, muted))) = (&self.audio, self.dock.volume)
                    {
                        // Fine wheels and touchpads tell of a notch in small parts.
                        self.wheel += m.wheel_delta();
                        let notches = self.wheel / 60;
                        self.wheel -= notches * 60;
                        let step = 0.01 * notches as f32;
                        a.set_level(((level + step) * 100.0).round() / 100.0);
                        if muted && notches > 0 {
                            a.set_mute(false); // as the keys do
                        }
                    }
                }
                Some(0)
            }
            NOTIFY_WINEVENTS => {
                let (events, overflowed) = winevent::drain();
                // Another window in front, or the fullscreen one behind it went away.
                let gone = |e: &winevent::WinEvent| {
                    matches!(
                        e.event,
                        winevent::EVENT_OBJECT_DESTROY
                            | winevent::EVENT_OBJECT_HIDE
                            | winevent::EVENT_OBJECT_CLOAKED
                            | winevent::EVENT_SYSTEM_MINIMIZESTART
                    ) && e.is_window_itself()
                        && self.fullscreen.iter().any(|(h, _)| *h == e.hwnd)
                };
                if events
                    .iter()
                    .any(|e| e.event == winevent::EVENT_SYSTEM_FOREGROUND || gone(e))
                {
                    self.update_fullscreen(win);
                }
                if !self.explorer
                    && events.iter().any(|e| {
                        e.event == winevent::EVENT_SYSTEM_MINIMIZESTART
                            || e.event == winevent::EVENT_OBJECT_SHOW
                                && e.is_window_itself()
                                && e.hwnd.is_minimized()
                    })
                {
                    win.set_timer(TIMER_PARK, PARK_MS);
                }
                self.follow_tray_menu(&events);
                self.look_for_folders(&events);
                if let Some(s) = &self.stock
                    && events.iter().any(|e| {
                        e.event == winevent::EVENT_OBJECT_SHOW
                            && e.is_window_itself()
                            && (s.is_taskbar(e.hwnd) || s.is_taskbar_popup(e.hwnd))
                    })
                {
                    s.enforce();
                }
                let before = self.dock.apps.items.len();
                let sig_before = self.dock.signature();
                let previewed = |dock: &Dock, key: &Option<String>| {
                    key.as_ref().and_then(|k| {
                        dock.apps
                            .items
                            .iter()
                            .find(|a| a.id() == *k)
                            .map(|a| a.windows.clone())
                    })
                };
                let preview_before = previewed(&self.dock, &self.preview_for);
                let fg_before = self.dock.list.foreground;
                if self.measure.is_none() {
                    self.follow_window_drag(win, &events);
                }
                if self.explorer && self.explorer_tray.is_some_and(|h| !h.is_window()) {
                    self.explorer_tray = None;
                    win.set_timer(TIMER_SHELL, SHELL_MS);
                }
                self.follow_desktops(win, &events);
                let changed = self.dock.list.apply(&events, overflowed);
                if debug() && changed {
                    eprintln!("winevents: {} events changed the list", events.len());
                }
                if changed {
                    if self.dock.list.foreground != fg_before
                        && let Some(fg) = self.dock.list.foreground
                    {
                        self.dock.apps.touch(fg);
                        // Or the one it belongs to, which is listed.
                        self.dock.apps.touch(crow_win32::otherwin::root_owner(fg));
                        self.group_comes(fg);
                        self.note_places();
                    }
                    self.refresh_apps(win);
                    self.follow_marks(win);
                    if self.dock.list.foreground != fg_before {
                        self.refresh_language(win, false);
                    }
                    let n = self.dock.apps.items.len();
                    if let Some(Hit::App(i)) = self.dock.hover
                        && i >= n
                    {
                        self.dock.hover = None;
                    }
                    let sig = self.dock.signature();
                    if self.preview_for.is_some()
                        && previewed(&self.dock, &self.preview_for) != preview_before
                    {
                        // The previewed app's windows changed: show those it has now.
                        let key = self.preview_for.clone();
                        let i = self
                            .dock
                            .apps
                            .items
                            .iter()
                            .position(|a| Some(a.id()) == key && !a.windows.is_empty());
                        self.stop_peek(win);
                        match i {
                            Some(i) => {
                                let there = self.hover_on;
                                self.on_dock(there, |app| app.show_preview(win, i));
                            }
                            None => self.hide_preview(win),
                        }
                    }
                    if n != before || (self.dock.labels && sig != sig_before) {
                        self.place(win);
                        self.tip_for = None;
                        self.update_tooltip(win);
                    } else if sig != sig_before {
                        self.request_frame(win);
                    }
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                if self.input_from.is_none() && !self.tracking_leave {
                    win.track_mouse_leave();
                    self.tracking_leave = true;
                }
                if m.wparam & 1 != 0 && self.drag_to(win, &m) {
                    return Some(0);
                }
                let hit = self.hit(win, &m);
                if self.hover_on != self.input_from {
                    self.hover_on = self.input_from;
                    self.request_frame(win);
                }
                self.set_hover(win, hit);
                Some(0)
            }
            WM_MOUSELEAVE => {
                if self.input_from.is_none() {
                    self.tracking_leave = false;
                }
                self.end_drag(win);
                self.linger(win);
                // Only the dock that has the hover clears it.
                if self.hover_on == self.input_from {
                    self.dock.pressed = None;
                    self.set_hover(win, None);
                }
                Some(0)
            }
            mirror::INPUT => {
                self.on_mirror_input(win, m.wparam, m.lparam);
                Some(0)
            }
            WM_LBUTTONDOWN => {
                self.hide_preview(win);
                self.dock.pressed = self.hit(win, &m);
                self.drag = match self.dock.pressed {
                    Some(Hit::App(i)) => Some(Drag {
                        from: self.point_dips(win, &m),
                        start_x: if self.shape.upright() {
                            self.point_dips(win, &m).1
                        } else {
                            self.point_dips(win, &m).0
                        },
                        index: i,
                        active: false,
                        pins_changed: false,
                    }),
                    _ => None,
                };
                self.request_frame(win);
                self.update_tooltip(win);
                Some(0)
            }
            WM_LBUTTONUP => {
                if self.end_drag(win) {
                    return Some(0);
                }
                let hit = self.hit(win, &m);
                let pressed = self.dock.pressed.take();
                if let Some(hit) = hit
                    && Some(hit) == pressed
                {
                    self.press(win, hit);
                }
                self.request_frame(win);
                self.tip_for = None;
                self.update_tooltip(win);
                Some(0)
            }
            WM_MBUTTONUP => {
                match self.hit(win, &m) {
                    // Middle click: another window of the app.
                    Some(Hit::App(i)) => {
                        self.hide_preview(win);
                        self.new_window(i);
                    }
                    Some(Hit::TrayIcon(i)) => self.click_tray_icon(i, Click::Middle, None),
                    Some(Hit::Volume) => {
                        if let (Some(a), Some((_, muted))) = (&self.audio, self.dock.volume) {
                            a.set_mute(!muted);
                        }
                    }
                    _ => {}
                }
                Some(0)
            }
            WM_RBUTTONUP => {
                self.hide_preview(win);
                match self.hit(win, &m) {
                    Some(hit @ (Hit::Start | Hit::App(_) | Hit::TrayIcon(_) | Hit::Clock)) => {
                        self.press_right(win, hit)
                    }
                    _ => self.dock_menu(win, self.point_dips(win, &m)),
                }
                Some(0)
            }
            COVERED => {
                self.update_fullscreen(win);
                Some(0)
            }
            NOTIFY_TRAY => {
                use crow_win32::{taskbarlist::MARKED, trayhost::BALLOON};
                if m.wparam == MARKED {
                    self.mark_changed(win, Hwnd::from_param(m.lparam as usize));
                    return Some(0);
                }
                // The other icons are read when their panel opens.
                self.refresh_tray_icons(win);
                if m.wparam == BALLOON {
                    self.show_balloon(win);
                }
                Some(0)
            }
            NOT_OPENED => {
                if let Some((text, offer)) = FAILURE.lock().ok().and_then(|mut f| f.take()) {
                    let icon = self.offered.offer(offer);
                    self.show_banner(banner::Balloon {
                        icon,
                        app: "CrowShell".into(),
                        image: None,
                        title: "It didn't open".into(),
                        text,
                        reply_to: win,
                    });
                }
                Some(0)
            }
            WM_DEVICECHANGE => {
                self.devices_changed(win, m.wparam);
                None
            }
            WM_TIMER if m.wparam == alarms::TIMER => {
                self.look_at_alarms(win);
                Some(0)
            }
            WM_TIMER if m.wparam == plugged::TIMER => {
                self.look_what_is_plugged(win);
                Some(0)
            }
            WM_TIMER if m.wparam == batteries::TIMER => {
                self.look_for_empty_batteries(win);
                Some(0)
            }
            WM_TIMER if m.wparam == bar::TIMER_FOCUS => {
                self.focus_tick(win);
                Some(0)
            }
            WM_TIMER if m.wparam == bar::TIMER_LOCKS => {
                self.look_at_locks(win);
                Some(0)
            }
            in_use::CHANGED => {
                self.in_use_changed(win);
                Some(0)
            }
            batteries::LOOKED => {
                self.batteries_looked(win);
                Some(0)
            }
            plugged::READY => {
                self.plug_news(win);
                Some(0)
            }
            banner::BALLOON_GONE if Offers::is_one(m.wparam as u64) => {
                if let Some(t) = self.offered.gone(m.wparam as u64, m.lparam != 0)
                    && let Err(e) = open_companion_args(&t, "")
                {
                    failed(&t, &e);
                }
                Some(0)
            }
            banner::BALLOON_GONE => {
                let ours = self.plug_banner_gone(m.wparam as u64, m.lparam != 0);
                if let Some(h) = self.tray_host.as_ref().filter(|_| !ours) {
                    h.balloon_gone(m.wparam as u64, m.lparam != 0);
                }
                Some(0)
            }
            NOTIFY_WINKEY => {
                use crow_win32::winkey::Action;
                let companion = |exe: &str, fallback: &str| {
                    if let Err(e) = open_companion_args(exe, fallback) {
                        failed(exe, &e);
                    }
                };
                if debug() {
                    eprintln!(
                        "winkey action {:?}, dock rect {:?}",
                        Action::from_wparam(m.wparam),
                        self.rect
                    );
                }
                match Action::from_wparam(m.wparam) {
                    Some(Action::Launcher) => self.toggle_start(win),
                    Some(Action::Search) => self.toggle_launcher(win),
                    Some(Action::Files) => companion("crowshell-files.exe", "explorer.exe"),
                    Some(Action::FindFiles) => {
                        companion("crowshell-files.exe --search", "explorer.exe");
                    }
                    Some(Action::Settings) => companion("crowshell-settings.exe", "ms-settings:"),
                    Some(Action::Tasks) => companion("crowshell-tasks.exe", "taskmgr.exe"),
                    Some(Action::QuickSettings) => self.toggle_quick(win),
                    Some(Action::Calendar) => self.toggle_calendar(win),
                    Some(Action::PowerMenu) => self.winx_menu(win),
                    Some(Action::Clipboard) => self.toggle_clipboard(win),
                    Some(Action::TaskView) if self.settings.flip3d => self.flip(win),
                    Some(Action::TaskView) => self.toggle_taskview(win),
                    Some(Action::Flip) => self.flip(win),
                    Some(a @ (Action::FadeIn | Action::FadeOut)) => {
                        if let Some(h) = Hwnd::from_param(m.lparam as usize) {
                            self.fade_step(h, a == Action::FadeIn);
                        }
                    }
                    Some(Action::Run) => self.toggle_run(win),
                    Some(Action::Screenshot) => self.screenshot(win, snip::Mode::Region),
                    Some(Action::ReadText) => self.screenshot(win, snip::Mode::Text),
                    Some(Action::Film) => self.screenshot(win, snip::Mode::Film),
                    Some(Action::FilmNow) => snip::film_now(),
                    Some(Action::ScreenNow) => self.screenshot(win, snip::Mode::Everything),
                    Some(Action::Browser) => shortcuts::open_browser(),
                    Some(Action::Emoji) => self.toggle_emoji(win),
                    Some(Action::ColorPicker) => companion("crowshell-colors.exe --pick", ""),
                    Some(Action::ShowDesktop) => self.show_desktop(),
                    Some(Action::MinimizeAll) => {
                        self.desktop_shown = None;
                        self.minimize_for_later();
                    }
                    Some(Action::RestoreAll) => self.bring_all_back(),
                    Some(Action::Project) => self.project_menu(win),
                    Some(Action::Cast) => {
                        companion("crowshell-settings.exe display", "ms-settings:");
                    }
                    Some(Action::Tray) => self.keys_to_tray(win),
                    Some(Action::NextTile) => self.keys_to_apps(win, true),
                    Some(Action::PreviousTile) => self.keys_to_apps(win, false),
                    Some(Action::Peek) => self.start_peek(win, None),
                    Some(Action::PeekEnd) => self.stop_peek(win),
                    Some(Action::Taller) => self.taller(true),
                    Some(Action::LessTall) => self.taller(false),
                    Some(Action::Numbers) => self.numbers(win),
                    Some(Action::Gadgets) => self.gadgets_to_front(),
                    Some(Action::Helper) => companion("crowshell-agent.exe", ""),
                    Some(Action::SwitchStay) => self.open_switcher(true, true),
                    Some(Action::Language) => self.language_keys(win),
                    Some(Action::NewWindow(i)) => self.new_window(i as usize),
                    Some(Action::DockApp(i)) => self.dock.click_app(i as usize),
                    Some(
                        a @ (Action::SnapLeft
                        | Action::SnapRight
                        | Action::SnapUp
                        | Action::SnapDown),
                    ) => self.snap(a),
                    Some(Action::MoveLeft) => self.move_to_display(snap::Side::Left),
                    Some(Action::MoveRight) => self.move_to_display(snap::Side::Right),
                    Some(Action::OnlyThis) => self.only_this(),
                    Some(Action::Accessibility) => {
                        companion(
                            "crowshell-settings.exe accessibility",
                            "ms-settings:easeofaccess",
                        );
                    }
                    Some(a @ (Action::MagnifyIn | Action::MagnifyOut | Action::MagnifyOff)) => {
                        use crow_win32::magnify::{Command, tell};
                        let told = tell(match a {
                            Action::MagnifyIn => Command::In,
                            Action::MagnifyOut => Command::Out,
                            _ => Command::Off,
                        });
                        if !told && a == Action::MagnifyIn {
                            companion("crowshell-magnifier.exe --in", "");
                        }
                    }
                    Some(Action::About) => {
                        companion("crowshell-settings.exe system", "ms-settings:about");
                    }
                    Some(Action::LockKey) => self.lock_key(win),
                    Some(Action::Terminal) => {
                        match Hwnd::find_by_class("CrowShell.Terminal.Quake") {
                            Some(h) => {
                                h.allow_foreground();
                                let toggle = msg::register("CrowShell.Terminal.Toggle");
                                h.post(toggle, 0, 0);
                            }
                            None => companion("crowshell-terminal.exe --quake", ""),
                        }
                    }
                    Some(Action::Lock) => {
                        if let Err(e) = crow_win32::session::lock() {
                            eprintln!("could not lock: {e}");
                        }
                    }
                    Some(Action::SwitchOpenNext) => self.open_switcher(true, false),
                    Some(Action::SwitchOpenPrev) => self.open_switcher(false, false),
                    Some(
                        a @ (Action::SwitchNext
                        | Action::SwitchPrev
                        | Action::SwitchUp
                        | Action::SwitchDown),
                    ) => {
                        if let Some((w, _, _)) = &self.switcher {
                            let how = match a {
                                Action::SwitchPrev => 0,
                                Action::SwitchNext => 1,
                                Action::SwitchUp => 2,
                                _ => 3,
                            };
                            w.win().post(switcher::STEP, how, 0);
                        }
                    }
                    Some(Action::SwitchClose) => {
                        if let Some((w, _, _)) = &self.switcher {
                            w.win().post(switcher::CLOSE, 0, 0);
                        }
                    }
                    Some(Action::SwitchCommit) => {
                        if let Some((w, _, _)) = &self.switcher {
                            w.win().post(switcher::COMMIT, 0, 0);
                        }
                    }
                    Some(
                        a @ (Action::VolumeUp
                        | Action::VolumeDown
                        | Action::VolumeMute
                        | Action::MediaPlayPause
                        | Action::MediaNext
                        | Action::MediaPrevious
                        | Action::MediaStop),
                    ) => self.media_key(win, a),
                    Some(Action::SwitchCancel) => {
                        if let Some((w, _, _)) = &self.switcher {
                            w.win().post(switcher::HIDE, 0, 0);
                        }
                    }
                    None => {}
                }
                Some(0)
            }
            quick_panel::PICKED => {
                self.on_quick_pick(win, m.wparam, m.lparam);
                Some(0)
            }
            quick_panel::CLOSED => {
                self.quick_open = false;
                self.quick_closed_at = Some(std::time::Instant::now());
                Some(0)
            }
            calendar_panel::PICKED => {
                if let Err(e) = open_companion_args("crowshell-settings.exe date", "ms-settings:") {
                    eprintln!("date settings: {e}");
                }
                Some(0)
            }
            calendar_panel::UNREAD => {
                if self.dock.unread != m.wparam {
                    // Whether one may be shown over what fills the screen is for the banner
                    // to say: some apps' always are.
                    if m.wparam > self.dock.unread
                        && let Some((w, _, _)) = &self.banner
                    {
                        w.win().post(banner::CHECK, self.filled().into(), 0);
                    }
                    self.dock.unread = m.wparam;
                    self.request_frame(win);
                }
                Some(0)
            }
            calendar_panel::CLOSED => {
                self.calendar_open = false;
                self.calendar_closed_at = Some(std::time::Instant::now());
                Some(0)
            }
            crow_win32::clipboard::WM_CLIPBOARDUPDATE => {
                if self.settings.clip_history {
                    if self.clip_reader.is_none() {
                        use crow_win32::clipboard::Reader;
                        self.clip_reader = Reader::start(win, clip_panel::COPIED)
                            .inspect_err(|e| eprintln!("the clipboard is not read: {e}"))
                            .ok();
                    }
                    if let Some(r) = &self.clip_reader {
                        r.ask();
                    }
                }
                Some(0)
            }
            clip_panel::COPIED => {
                while let Some(c) = self.clip_reader.as_ref().and_then(|r| r.take()) {
                    if self.settings.clip_history {
                        self.clip.borrow_mut().add(c);
                    }
                }
                Some(0)
            }
            snip::SAVED => {
                if let Some(said) = snip::said(&m) {
                    self.show_osd(win, said);
                }
                Some(0)
            }
            snip::CLOSED => Some(0),
            emoji_panel::CLOSED => {
                self.emoji_open = false;
                self.emoji_closed_at = Some(std::time::Instant::now());
                Some(0)
            }
            taskview::CLOSED => {
                self.taskview_open = false;
                Some(0)
            }
            clip_panel::CLOSED => {
                self.clip_open = false;
                self.clip_closed_at = Some(std::time::Instant::now());
                Some(0)
            }
            clip_panel::PASTE => {
                self.paste_clip(win, m.wparam as u64);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PASTE => {
                win.kill_timer(TIMER_PASTE);
                crow_win32::input::send_paste();
                Some(0)
            }
            monitor_panel::PICKED => {
                if m.wparam == monitor_panel::PICK_TASKS
                    && let Err(e) = open_companion("crowshell-tasks.exe", "taskmgr.exe")
                {
                    eprintln!("could not start Tasks: {e}");
                }
                Some(0)
            }
            NOTIFY_SENSORS => {
                if let Some(w) = &self.gpu_watch {
                    self.pc_hist.sensors = w.latest();
                    if self.monitor_open {
                        self.push_monitor(win, monitor_panel::UPDATE);
                    }
                }
                Some(0)
            }
            monitor_panel::CLOSED => {
                self.monitor_open = false;
                self.gpu_watch = None;
                self.monitor_closed_at = Some(std::time::Instant::now());
                Some(0)
            }
            tray_panel::PICKED => {
                self.on_tray_pick(win, m.wparam, m.lparam);
                Some(0)
            }
            menu::PICKED => {
                self.on_menu_pick(win, m.wparam);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PREVIEW_SHOW => {
                win.kill_timer(TIMER_PREVIEW_SHOW);
                if let Some(i) = self.hovered_app_with_windows()
                    && self.dock.pressed.is_none()
                {
                    let there = self.hover_on;
                    self.on_dock(there, |app| app.show_preview(win, i));
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PREVIEW_HIDE => {
                win.kill_timer(TIMER_PREVIEW_HIDE);
                let over_its_tile = self
                    .hovered_app_with_windows()
                    .is_some_and(|i| self.preview_for == Some(self.dock.apps.items[i].id()));
                if !self.preview_hovered && !over_its_tile {
                    self.hide_preview(win);
                    self.update_tooltip(win);
                }
                Some(0)
            }
            preview::ENTERED => {
                self.preview_hovered = true;
                win.kill_timer(TIMER_PREVIEW_HIDE);
                Some(0)
            }
            preview::LEFT => {
                self.preview_hovered = false;
                if self.preview_for.is_some() {
                    win.set_timer(TIMER_PREVIEW_HIDE, PREVIEW_GRACE_MS);
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_TRAY_QUIT => {
                win.kill_timer(TIMER_TRAY_QUIT);
                self.finish_tray_quit();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PC => {
                self.numbers_due(win);
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_CLOCK => {
                self.update_clock(win);
                self.note_places();
                self.check_plan();
                // A desktop that crashed comes back. Without one, the next Explorer window
                // another app opens would make Explorer the shell.
                if !self.explorer && !self.calling_explorer {
                    self.apply_desktop();
                }
                Some(0)
            }
            WM_SETTINGCHANGE => {
                // "Environment", among others: programs started from here get the new
                // variables, as they do from Explorer.
                if m.wparam == 0 && m.lparam != 0 {
                    crow_win32::environment::reload();
                }
                if m.wparam == msg::SPI_SETDESKWALLPAPER {
                    self.check_wallpaper(win, true);
                }
                self.update_clock(win);
                None
            }
            WM_TIMECHANGE => {
                self.update_clock(win);
                None
            }
            WM_POWERBROADCAST => {
                if let Some(on) = crow_win32::power::display_on(&m) {
                    self.numbers.dark = !on;
                    if on {
                        self.docks_back(win);
                    }
                }
                if m.wparam == PBT_APMRESUMEAUTOMATIC as usize {
                    if self.night > 0.0 || crow_win32::nightlight::corrects() {
                        crow_win32::nightlight::set(self.night);
                    }
                    self.update_clock(win);
                    // Windows takes a hook away, and doesn't say so, that was too slow for
                    // it, as anything may be just now; nothing else answers these keys.
                    if self.win_key.take().is_some() {
                        self.apply_win_key(win);
                    }
                }
                if m.wparam == PBT_APMPOWERSTATUSCHANGE as usize {
                    self.check_plan();
                }
                None
            }
            // The user signs out: Windows ends the dock now, and the supervisor is not to take
            // it for a crash. (`WM_QUERYENDSESSION` asks nothing: the default says yes.)
            WM_ENDSESSION if m.wparam != 0 && self.measure.is_none() => {
                std::process::exit(SIGNED_OUT.into())
            }
            WM_DESTROY => {
                self.end_plans();
                if self.night > 0.0 {
                    crow_win32::nightlight::set(0.0);
                }
                self.banner = None;
                self.give_work_back(|_| false);
                // Quitting CrowShell gives Explorer's desktop back. A dock that only starts
                // again (an update) leaves CrowShell's where it is.
                let quit = QUIT.load(std::sync::atomic::Ordering::SeqCst);
                // And the fans go back to the BIOS and the graphics driver.
                if quit && self.measure.is_none() {
                    crow_fans::worker::quit();
                }
                if (quit || self.explorer)
                    && let Some(h) = crow_win32::Hwnd::find_by_class("CrowShell.Desktop")
                {
                    h.post(WM_CLOSE, 0, 0);
                }
                self.shortcut_keys = Default::default();
                crow_win32::clipboard::stop_listening(win);
                win.kill_timer(TIMER_PASTE);
                self.clip_panel = None;
                self.taskview = None;
                self.end_multitask();
                self.drop_snapping();
                self.undo_tricks();
                self.drop_marks();
                self.drop_shortcuts();
                self.drop_aero();
                self.drop_strips();
                self.refuse_drops();
                self.snip = None;
                self.emoji = None;
                win.kill_timer(TIMER_CLOCK);
                win.kill_timer(TIMER_PC);
                win.kill_timer(TIMER_TRAY_QUIT);
                win.kill_timer(TIMER_PREVIEW_SHOW);
                win.kill_timer(TIMER_PREVIEW_HIDE);
                self.preview = None;
                self.win_key = None;
                self.tray_host = None;
                self.tray_panel = None;
                self.monitor = None;
                self.mirrors.clear();
                self.switcher = None;
                self.osd = None;
                self.quick = None;
                self.calendar = None;
                self.tooltip = None;
                self.menu = None;
                self.launcher = None;
                self.classic = None;
                self.run_box = None;
                self.audio = None;
                self.network = None;
                self.hotkey = None;
                self.appbar = None; // ABM_REMOVE: give the band back
                self.stock = None; // restore the stock taskbar
                self.hooks.clear();
                self.cover_watch = None;
                msg::post_quit(0);
                Some(0)
            }
            _ if self.shell_said(win, &m) => Some(0),
            _ => None,
        }
    }
}

enum Mode {
    Run {
        hide_taskbar: bool,
        /// Explorer is about to come ([`as_shell::Way::Early`]).
        await_explorer: bool,
    },
    RestoreTaskbar,
    ShowWindows,
    Snapshot(String),
    SnapshotLauncher(String, String),
    SnapshotMenu(String),
    SnapshotTray(String),
    SnapshotMonitor(String),
    SnapshotQuick(String),
    SnapshotCalendar(String),
    SnapshotBanner(String),
    SnapshotClipboard(String),
    SnapshotTaskView(String),
    SnapshotSwitcher(String, usize),
    SnapshotScreenshot(String),
    SnapshotEmoji(String),
    SnapshotOsd(String),
    SnapshotPeek(String),
    SnapshotPreview(String),
    SnapshotJump(String),
    SnapshotFolder(String, String),
    SnapshotClassic(String, String),
    SnapshotRun(String),
    SnapshotLayouts(String),
    SnapshotAssist(String),
    SnapshotFlip(String),
    Supervise(Way),
    Unshell,
    Uninstalling,
    /// Seconds to idle, and how often to open and close every panel.
    Measure(u32, usize, usize),
}

fn parse_args() -> Result<Mode, String> {
    let mut mode = Mode::Run {
        hide_taskbar: true,
        await_explorer: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--keep-taskbar" => {
                mode = Mode::Run {
                    hide_taskbar: false,
                    await_explorer: false,
                }
            }
            AWAIT_EXPLORER => {
                mode = Mode::Run {
                    hide_taskbar: true,
                    await_explorer: true,
                }
            }
            "--restore-taskbar" => mode = Mode::RestoreTaskbar,
            "--supervise" => mode = Mode::Supervise(Way::Beside),
            signin::TASK => mode = Mode::Supervise(Way::Early),
            signin::AS_SHELL => mode = Mode::Supervise(Way::Shell),
            "--unshell" => mode = Mode::Unshell,
            "--uninstalling" => mode = Mode::Uninstalling,
            "--show-windows" => mode = Mode::ShowWindows,
            "--measure" => {
                let seconds = it.next().and_then(|v| v.parse().ok()).unwrap_or(30);
                let rounds = it.next().and_then(|v| v.parse().ok()).unwrap_or(2);
                let events = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                mode = Mode::Measure(seconds, rounds, events);
            }
            "--snapshot" => {
                mode = Mode::Snapshot(it.next().ok_or("--snapshot needs a file path")?);
            }
            "--snapshot-launcher" => {
                let path = it.next().ok_or("--snapshot-launcher needs a file path")?;
                mode = Mode::SnapshotLauncher(path, it.next().unwrap_or_default());
            }
            "--snapshot-quick" => {
                mode = Mode::SnapshotQuick(it.next().ok_or("--snapshot-quick needs a file path")?);
            }
            "--snapshot-osd" => {
                mode = Mode::SnapshotOsd(it.next().ok_or("--snapshot-osd needs a file path")?);
            }
            "--snapshot-preview" => {
                let path = it.next().ok_or("--snapshot-preview needs a file path")?;
                mode = Mode::SnapshotPreview(path);
            }
            "--snapshot-peek" => {
                mode = Mode::SnapshotPeek(it.next().ok_or("--snapshot-peek needs a file path")?);
            }
            "--snapshot-jump" => {
                mode = Mode::SnapshotJump(it.next().ok_or("--snapshot-jump needs a file path")?);
            }
            "--snapshot-folder" => {
                let path = it.next().ok_or("--snapshot-folder needs a file path")?;
                let dir = it.next().unwrap_or_else(|| "C:\\".into());
                mode = Mode::SnapshotFolder(path, dir);
            }
            "--snapshot-classic" => {
                let path = it.next().ok_or("--snapshot-classic needs a file path")?;
                mode = Mode::SnapshotClassic(path, it.next().unwrap_or_default());
            }
            "--snapshot-layouts" => {
                mode =
                    Mode::SnapshotLayouts(it.next().ok_or("--snapshot-layouts needs a file path")?);
            }
            "--snapshot-assist" => {
                mode =
                    Mode::SnapshotAssist(it.next().ok_or("--snapshot-assist needs a file path")?);
            }
            "--snapshot-run" => {
                mode = Mode::SnapshotRun(it.next().ok_or("--snapshot-run needs a file path")?);
            }
            "--snapshot-flip" => {
                mode = Mode::SnapshotFlip(it.next().ok_or("--snapshot-flip needs a file path")?);
            }
            "--snapshot-emoji" => {
                mode = Mode::SnapshotEmoji(it.next().ok_or("--snapshot-emoji needs a file path")?);
            }
            "--snapshot-screenshot" => {
                mode = Mode::SnapshotScreenshot(
                    it.next().ok_or("--snapshot-screenshot needs a file path")?,
                );
            }
            "--snapshot-switcher" => {
                let path = it.next().ok_or("--snapshot-switcher needs a file path")?;
                let n = it.next().and_then(|n| n.parse().ok()).unwrap_or(7);
                mode = Mode::SnapshotSwitcher(path, n);
            }
            "--snapshot-taskview" => {
                mode = Mode::SnapshotTaskView(
                    it.next().ok_or("--snapshot-taskview needs a file path")?,
                );
            }
            "--snapshot-clipboard" => {
                mode = Mode::SnapshotClipboard(
                    it.next().ok_or("--snapshot-clipboard needs a file path")?,
                );
            }
            "--snapshot-banner" => {
                mode =
                    Mode::SnapshotBanner(it.next().ok_or("--snapshot-banner needs a file path")?);
            }
            "--snapshot-calendar" => {
                mode = Mode::SnapshotCalendar(
                    it.next().ok_or("--snapshot-calendar needs a file path")?,
                );
            }
            "--snapshot-monitor" => {
                mode =
                    Mode::SnapshotMonitor(it.next().ok_or("--snapshot-monitor needs a file path")?);
            }
            "--snapshot-tray" => {
                mode = Mode::SnapshotTray(it.next().ok_or("--snapshot-tray needs a file path")?);
            }
            "--snapshot-menu" => {
                mode = Mode::SnapshotMenu(it.next().ok_or("--snapshot-menu needs a file path")?);
            }
            "-h" | "--help" => return Err(String::new()),
            v => return Err(format!("unknown argument {v}")),
        }
    }
    Ok(mode)
}

/// The dock's argument when Explorer is about to come.
const AWAIT_EXPLORER: &str = "--await-explorer";
/// `ABOVE_NORMAL_PRIORITY_CLASS`: until it is seen.
/// <https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags>
const ABOVE_NORMAL: u32 = 0x8000;

/// Crashes within this window count toward giving up.
const CRASH_WINDOW: std::time::Duration = std::time::Duration::from_secs(120);
/// After this many crashes inside the window, the supervisor stops and gives the stock
/// taskbar back instead of looping.
const MAX_CRASHES: usize = 3;

/// Exit code of a dock that could not run.
const FAILED: u8 = 3;
/// Exit code of a dock that found another one there. Not 1, which is what a program ends with
/// that Tasks or Task Manager ends: the dock is to come back then.
const THERE_ALREADY: u8 = 5;
/// Exit code of a dock that Windows told that the user signs out.
const SIGNED_OUT: u8 = 4;
/// Between attempts to start a dock that keeps crashing, when there is nothing to fall back on.
const LAST_RESORT: std::time::Duration = std::time::Duration::from_secs(30);

/// What the supervisor does after the dock exits.
#[derive(Debug, PartialEq, Eq)]
enum AfterExit {
    /// The user quit (0), or another dock is already running ([`THERE_ALREADY`]): stop.
    Stop,
    Restart,
    /// Windows ended it, as the user signs out, and will end the supervisor, too; should that
    /// be called off, it is started again.
    SignedOut,
    /// Too many crashes in a row: restore the stock taskbar and stop.
    GiveUp,
}

/// Decides from the dock's exit code, whether the user signs out, and the recent crash times
/// (pure; unit tested).
fn after_exit(
    code: Option<i32>,
    signs_out: bool,
    crashes: &mut std::collections::VecDeque<std::time::Instant>,
    now: std::time::Instant,
) -> AfterExit {
    /// What programs end with that Windows ends then (`DBG_TERMINATE_PROCESS`), or that can't
    /// begin any more (`STATUS_DLL_INIT_FAILED_LOGOFF`).
    const BY_WINDOWS: [u32; 2] = [0x4001_0004, 0xC000_026B];
    if code.is_some_and(|c| c == 0 || c == i32::from(THERE_ALREADY)) {
        return AfterExit::Stop;
    }
    let ended = |c: i32| c == i32::from(SIGNED_OUT) || BY_WINDOWS.contains(&(c as u32));
    if signs_out || code.is_some_and(ended) {
        return AfterExit::SignedOut;
    }
    crashes.push_back(now);
    while crashes
        .front()
        .is_some_and(|t| now.duration_since(*t) > CRASH_WINDOW)
    {
        crashes.pop_front();
    }
    if crashes.len() >= MAX_CRASHES {
        AfterExit::GiveUp
    } else {
        AfterExit::Restart
    }
}

/// `--supervise` (what the sign-in entry runs): starts the dock and waits for it; after a
/// crash it starts it again (the new dock repairs the taskbar state the old one left), up to
/// [`MAX_CRASHES`] within [`CRASH_WINDOW`]. Blocking waits only; no window of its own.
/// Whether the supervisor starts the startup apps: only when Explorer isn't running in this
/// session (then CrowShell is the shell, and Explorer isn't there to start them), and only
/// once per sign-in (`last` is the logon session it last ran for). Pure; unit tested.
fn should_start_apps(explorer: bool, last: Option<u64>, now: Option<u64>) -> bool {
    !explorer && now.is_some() && last != now
}

/// How long after the sign-in startup apps are started.
const STARTUP_WITHIN: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// Starts what Explorer starts at sign-in when it is the shell: the Run keys (user, machine,
/// 32-bit) and both Startup folders, CrowShell's own entry left out. Only when CrowShell is
/// the shell, once per sign-in (the logon session id is kept in
/// `%LOCALAPPDATA%\CrowShell\startup-ran`).
///
/// Entries turned off in Task Manager or Windows' Startup apps page stay off. Not long after
/// the sign-in only: a dock started later (Explorer was closed) must not start apps the user
/// has closed since. In a process of its own, and on a thread of it: what is to run once, for
/// all users, is waited for first (`crow_win32::runonce`), as installers want it.
fn start_startup_apps() {
    let recent = crow_win32::session::signed_in_for().is_some_and(|d| d < STARTUP_WITHIN);
    if !recent || std::env::var_os("CROWSHELL_NO_STARTUP").is_some() {
        return;
    }
    // Starting programs brings Windows' shell into the process that does it, and the
    // supervisor is there for good.
    let helper =
        std::env::current_exe().and_then(|e| std::process::Command::new(e).arg(START_APPS).spawn());
    if let Err(e) = helper {
        eprintln!("supervisor: {e}");
        start_apps();
    }
}

/// `crowshell --start-apps`: does that, and ends.
const START_APPS: &str = "--start-apps";

/// Where the sign-in is kept that startup apps were started at last.
fn startup_marker() -> Option<std::path::PathBuf> {
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(dir.join("CrowShell").join("startup-ran"))
}

/// They have been started at this sign-in: by CrowShell, or by Explorer, which is the shell.
/// (It is closed soon after, perhaps; a supervisor that is started then isn't to do it again.)
fn startup_apps_ran() {
    let Some((m, id)) = startup_marker().zip(crow_win32::session::logon_id()) else {
        return;
    };
    if let Some(dir) = m.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&m, id.to_string()) {
        eprintln!("{}: {e}", m.display());
    }
}

fn start_apps() {
    let last = startup_marker()
        .and_then(|m| std::fs::read_to_string(m).ok())
        .and_then(|t| t.trim().parse::<u64>().ok());
    let now = crow_win32::session::logon_id();
    // Where CrowShell is the shell, an Explorer some program started only shows a folder.
    let explorer = match signin::is_shell() {
        true => crow_win32::taskbar::primary().is_some(),
        false => crow_win32::session::explorer_running(),
    };
    if !should_start_apps(explorer, last, now) {
        return;
    }
    startup_apps_ran();
    let drives = std::thread::Builder::new()
        .name("network-drives".into())
        .spawn(|| {
            for (d, r) in crow_win32::netdrives::all_again() {
                match r {
                    Ok(()) => eprintln!("supervisor: {} is connected", d.letter),
                    Err(e) => eprintln!("supervisor: {} is not connected: {e}", d.letter),
                }
            }
        });
    // Settings > Startup apps: they may wait a little.
    let wait = crow_config::Settings::load().startup_delay;
    let apps = std::thread::Builder::new()
        .name("startup-apps".into())
        .spawn(move || {
            let _com = crow_win32::com::init_sta();
            run_once_for_all();
            std::thread::sleep(std::time::Duration::from_secs(wait.into()));
            start_them();
            run_once(false);
        });
    for t in [drives, apps].into_iter().flatten() {
        let _ = t.join();
    }
}

/// Between two startup apps.
const BETWEEN_APPS: std::time::Duration = std::time::Duration::from_millis(250);
/// What is to be run once for all users, which takes an administrator: Windows asks, and only
/// when there is something. One who can't is not asked; it waits for one who can.
fn run_once_for_all() {
    let all = crow_win32::runonce::list();
    if !all.iter().any(|o| o.place.all_users()) {
        return;
    }
    if crow_win32::elevation::elevated() {
        run_once(true);
    } else if crow_win32::elevation::could() {
        use crow_win32::elevated;
        if let Err(e) = elevated::this().and_then(|exe| elevated::run(&exe, RUN_ONCE)) {
            eprintln!("supervisor: what is to run once waits: {e}");
        }
    }
}

/// `crowshell --run-once`: this program as an administrator, for that.
const RUN_ONCE: &str = "--run-once";

fn run_once(all_users: bool) {
    crow_win32::runonce::run(all_users, &mut |o, r| match r {
        Ok(()) => eprintln!("supervisor: ran {} once", o.name),
        Err(e) => eprintln!("supervisor: could not run {}: {e}", o.name),
    });
}

fn start_them() {
    let me = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().to_lowercase());
    use crow_win32::startup::Location;
    for e in crow_win32::startup::list() {
        let ours = e.name.eq_ignore_ascii_case("CrowShell")
            || e.program.as_ref().map(|p| p.to_lowercase()) == me;
        if ours || !e.enabled {
            continue;
        }
        let r = match e.location {
            Location::UserFolder | Location::CommonFolder => crow_win32::shell::open(&e.command),
            _ => {
                let command = crow_win32::startup::expand_env(&e.command);
                let (program, args) = crow_win32::installed::split_command(&command);
                crow_win32::shell::run(&program, &args)
            }
        };
        // One after the other, so that they don't all read the disk at once.
        std::thread::sleep(BETWEEN_APPS);
        match r {
            Ok(()) => eprintln!("supervisor: started {}", e.name),
            Err(err) => eprintln!("supervisor: could not start {}: {err}", e.name),
        }
    }
}

/// Waits for the dock to end and returns its exit code, or ends it (`None`) when it stopped
/// working: it gave no answer several times in a row, stuck inside a handler waiting for
/// something that never comes.
fn watch_over(dock: &mut std::process::Child) -> std::io::Result<Option<i32>> {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let pid = dock.id();
    let (ended, rx) = channel::<()>();
    let watch = std::thread::spawn(move || {
        let ping = msg::register(PING);
        let mut failures = 0;
        while rx.recv_timeout(PING_EVERY) == Err(RecvTimeoutError::Timeout) {
            // No window yet: it is starting.
            let alive = Hwnd::find_by_class(CLASS).is_none_or(|h| h.ask(ping, 2000) == Some(ALIVE));
            failures = if alive { 0 } else { failures + 1 };
            // Fans whose keepers were both killed would stay at the speed they had.
            start_fans(crow_fans::worker::stranded);
            if failures >= PING_FAILURES {
                eprintln!("supervisor: the dock stopped answering; starting it again");
                return crow_win32::procs::terminate(pid).is_ok();
            }
        }
        false
    });
    let status = dock.wait();
    drop(ended);
    // Windows of other desktops, that a dock which crashed left hidden.
    if Hwnd::find_by_class(CLASS).is_none() {
        multitask::rescue();
    }
    let stuck = watch.join().unwrap_or(false);
    Ok(if stuck { None } else { status?.code() })
}

/// The rest of the sign-in, on a thread, once the dock and the desktop are seen: Windows'
/// welcome goes, and the startup apps, which would only be in the way before, are started.
fn when_seen(way: Way, seen: as_shell::Seen) {
    let rest = move || {
        seen.wait();
        trace::mark("seen");
        if way == Way::Shell {
            as_shell::welcome_is_over();
        }
        if way != Way::Early {
            start_startup_apps();
        }
    };
    if let Err(e) = std::thread::Builder::new().spawn(rest) {
        eprintln!("supervisor: {e}");
    }
}

fn supervise(way: Way) -> crow_win32::Result<i32> {
    use std::os::windows::process::CommandExt;
    if way == Way::Shell {
        if crow_win32::taskbar::primary().is_some() {
            as_shell::wait_for_the_end();
        }
        if let Some(why) = as_shell::refusal() {
            as_shell::give_up(why);
            as_shell::wait_for_the_end();
        }
        as_shell::wait_for_dock();
        // The user quit that dock, and has Windows' desktop now.
        if crow_win32::taskbar::primary().is_some() {
            as_shell::wait_for_the_end();
        }
        as_shell::watch();
    }
    // The task is left over from before CrowShell was the shell: it would get in the way.
    if way == Way::Early && signin::is_shell() {
        return Ok(0);
    }
    let desktop = match way {
        Way::Beside => crow_win32::taskbar::primary().is_none(),
        Way::Early => false,
        Way::Shell => true,
    };
    let mut seen = Some(as_shell::Seen::new(desktop));
    if desktop {
        as_shell::start_desktop();
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("supervisor: where is the dock? {e}");
            return Ok(1);
        }
    };
    let mut crashes = std::collections::VecDeque::new();
    loop {
        // Given up while it waited to start the dock again.
        if as_shell::given_up() {
            as_shell::wait_for_the_end();
        }
        let mut dock = std::process::Command::new(&exe);
        if way == Way::Early && seen.is_some() {
            dock.arg(AWAIT_EXPLORER);
        }
        let dock = dock.creation_flags(ABOVE_NORMAL).spawn();
        if let Some(seen) = seen.take() {
            when_seen(way, seen);
        }
        let status = dock.and_then(|mut dock| watch_over(&mut dock));
        if as_shell::given_up() {
            as_shell::wait_for_the_end();
        }
        let code = match status {
            Ok(code) => code,
            Err(e) => {
                eprintln!("supervisor: could not start the dock: {e}");
                if way == Way::Shell {
                    as_shell::give_up("CrowShell's dock can't be started.");
                    as_shell::wait_for_the_end();
                }
                return Ok(1);
            }
        };
        let signs_out = crow_win32::session::ending();
        match after_exit(code, signs_out, &mut crashes, std::time::Instant::now()) {
            // Counted as a crash, it would cost CrowShell its place as the shell.
            AfterExit::SignedOut => loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if !crow_win32::session::ending() {
                    break;
                }
            },
            // To Windows, a shell that ends with 1 means to.
            AfterExit::Stop => return Ok((way == Way::Shell).into()),
            AfterExit::GiveUp if way == Way::Shell => {
                as_shell::give_up("CrowShell's dock keeps crashing.");
                as_shell::wait_for_the_end();
            }
            AfterExit::Restart => {
                eprintln!("supervisor: the dock ended with {code:?}; starting it again");
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            AfterExit::GiveUp if crow_win32::taskbar::primary().is_none() => {
                // Without Explorer there is no taskbar to go back to, and starting Explorer is
                // the user's choice only.
                eprintln!("supervisor: the dock keeps crashing; trying again in a while");
                std::thread::sleep(LAST_RESORT);
            }
            AfterExit::GiveUp => {
                eprintln!("supervisor: the dock keeps crashing; restoring the stock taskbar");
                let _ = std::process::Command::new(&exe)
                    .arg("--restore-taskbar")
                    .status();
                return Ok(1);
            }
        }
    }
}

fn main() -> ExitCode {
    trace::mark("main");
    // Before anything touches the standard output these write to.
    let helper: Vec<String> = std::env::args().skip(1).collect();
    if let [what, px, ids @ ..] = helper.as_slice()
        && (what == app_list::LIST || what == app_list::ICONS)
    {
        let _com = crow_win32::com::init_sta();
        let px = px.parse().unwrap_or(40);
        let r = if what == app_list::LIST {
            app_list::write_list(px)
        } else {
            app_list::write_icons(px, ids)
        };
        return match r {
            Ok(code) => ExitCode::from(code as u8),
            Err(e) => {
                eprintln!("{what}: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if let [what, d, first @ ..] = helper.as_slice()
        && what == emoji_pictures::HELPER
    {
        let _com = crow_win32::com::init_sta();
        let first: Vec<usize> = first.iter().filter_map(|i| i.parse().ok()).collect();
        let code = emoji_pictures::write(d.parse().unwrap_or(dpi::BASE_DPI), &first);
        return ExitCode::from(code.unwrap_or(1) as u8);
    }
    if helper == [batteries::HELPER] {
        return ExitCode::from(batteries::helper() as u8);
    }
    if helper == [RUN_ONCE] {
        let _com = crow_win32::com::init_sta();
        if crow_win32::elevation::elevated() {
            run_once(true);
        }
        return ExitCode::SUCCESS;
    }
    if helper == [START_APPS] {
        start_apps();
        return ExitCode::SUCCESS;
    }
    if helper == [gpu::HELPER] {
        return ExitCode::from(gpu::helper() as u8);
    }
    console::attach_parent();
    let mode = match parse_args() {
        Ok(m) => m,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}");
            }
            eprintln!("usage: crowshell [--keep-taskbar | --restore-taskbar | --snapshot out.png]");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    // Keep the apartment alive until every window and image is gone. The supervisor has none,
    // and stays as small as it can.
    let _com = (!matches!(mode, Mode::Supervise(_)))
        .then(crow_win32::com::init_sta)
        .and_then(|r| {
            r.inspect_err(|e| eprintln!("COM unavailable, icons and glass disabled: {e}"))
                .ok()
        });
    // Things can be dropped on the dock.
    let _ole = matches!(mode, Mode::Run { .. } | Mode::Measure(..))
        .then(crow_win32::com::init_ole)
        .and_then(|r| r.inspect_err(|e| eprintln!("OLE unavailable: {e}")).ok());
    let result = match mode {
        Mode::Run {
            hide_taskbar,
            await_explorer,
        } => {
            if Hwnd::find_by_class(CLASS).is_some() {
                eprintln!("CrowShell dock is already running");
                return ExitCode::from(THERE_ALREADY);
            }
            if stock_taskbar::repair() {
                eprintln!("restored the stock taskbar left hidden by a previous run");
            }
            run(hide_taskbar, await_explorer, None)
        }
        Mode::Measure(seconds, rounds, events) => {
            let run_ = measure::Run::new(seconds, rounds, events);
            run(false, false, Some(run_))
        }
        Mode::RestoreTaskbar => {
            if Hwnd::find_by_class(CLASS).is_some() {
                eprintln!("the dock is running: quit it to restore the taskbar");
                return ExitCode::from(1);
            }
            if stock_taskbar::repair() {
                eprintln!("stock taskbar restored");
            } else {
                eprintln!("nothing to restore");
            }
            multitask::rescue();
            // Tray icons sent to a dock that crashed come back to Explorer's tray.
            crow_win32::trayhost::broadcast_taskbar_created();
            Ok(0)
        }
        Mode::Supervise(way) => supervise(way),
        Mode::Unshell => signin::give_back().map(|()| {
            println!("Windows starts Explorer again, the next time you sign in");
            0
        }),
        // Folders and console programs open in Windows' own again, before ours are gone.
        Mode::Uninstalling => {
            use crow_win32::{folderverb, handoff};
            let folders = folderverb::is_on().then(folderverb::turn_off);
            let consoles = (handoff::is_on() || handoff::is_partly_on()).then(handoff::turn_off);
            for e in [folders, consoles]
                .into_iter()
                .flatten()
                .filter_map(Result::err)
            {
                eprintln!("not all of it is as it was: {e}");
            }
            signin::give_back().map(|()| 0)
        }
        Mode::ShowWindows => {
            println!("{} windows shown", multitask::rescue());
            Ok(0)
        }
        Mode::Snapshot(path) => snapshot(&path),
        Mode::SnapshotLauncher(path, query) => {
            hide_windows_apps(&snapshot_settings());
            launcher::snapshot(&path, &query)
        }
        // CROWSHELL_SNAPSHOT_MENU=1: the dock's own menu, with that entry open.
        Mode::SnapshotMenu(path) => match std::env::var("CROWSHELL_SNAPSHOT_MENU") {
            // The menu of an app's windows (Shift and the right button).
            Ok(open) if open == "windows" => {
                menu::snapshot_of(&path, cascade::group_for_picture(), None).map(|()| 0)
            }
            Ok(open) => {
                let windows = cascade::entries(Some(cascade::Kind::Cascade), false);
                let entries = bar::menu(&snapshot_settings(), windows);
                menu::snapshot_of(&path, entries, open.parse().ok()).map(|()| 0)
            }
            Err(_) => menu::snapshot(&path),
        },
        Mode::SnapshotTray(path) => snapshot_tray(&path),
        Mode::SnapshotMonitor(path) => snapshot_monitor(&path).map(|()| 0),
        Mode::SnapshotBanner(path) => banner::snapshot(&path).map(|()| 0),
        Mode::SnapshotCalendar(path) => calendar_panel::snapshot(&path).map(|()| 0),
        Mode::SnapshotClipboard(path) => clip_panel::snapshot(&path).map(|()| 0),
        Mode::SnapshotTaskView(path) => taskview::snapshot(&path).map(|()| 0),
        Mode::SnapshotSwitcher(path, n) => {
            let screen = snapshot_screen().unwrap_or((1920, 1000));
            switcher::snapshot(&path, n, screen).map(|()| 0)
        }
        Mode::SnapshotScreenshot(path) => snip::snapshot(&path).map(|()| 0),
        Mode::SnapshotEmoji(path) => emoji_panel::snapshot(&path).map(|()| 0),
        Mode::SnapshotPreview(path) => preview::snapshot(&path).map(|()| 0),
        Mode::SnapshotPeek(path) => peek::snapshot(&path).map(|()| 0),
        Mode::SnapshotJump(path) => jump::snapshot(&path).map(|()| 0),
        Mode::SnapshotFolder(path, dir) => quick::snapshot(&path, &dir).map(|()| 0),
        Mode::SnapshotClassic(path, q) => classic::snapshot(&path, &q).map(|()| 0),
        Mode::SnapshotLayouts(path) => snap_layouts::snapshot(&path).map(|()| 0),
        Mode::SnapshotAssist(path) => snap_assist::snapshot(&path).map(|()| 0),
        Mode::SnapshotRun(path) => run_box::snapshot(&path).map(|()| 0),
        Mode::SnapshotFlip(path) => flip::snapshot(&path).map(|()| 0),
        Mode::SnapshotOsd(path) => {
            osd::snapshot(&path, osd::Content::Volume(crow_win32::audio::peek())).map(|()| 0)
        }
        Mode::SnapshotQuick(path) => {
            let devices = crow_win32::sound::devices().unwrap_or_default();
            let out = devices.iter().find(|d| d.output && d.default);
            let state = quick_panel::State {
                night: true,
                quiet: false,
                colors: false,
                tiles: snapshot_settings().quick_tiles(),
                volume: out.and_then(|d| d.volume),
                output: out.map(|d| d.name.clone()).unwrap_or_default(),
                outputs: devices
                    .iter()
                    .filter(|d| d.output)
                    .map(|d| (d.name.clone(), d.default))
                    .collect(),
                mic_muted: Some(false),
                media: crow_win32::media::peek().map(|n| (n.title, n.artist, n.playing)),
                network: crow_win32::network::current()
                    .map(|n| {
                        (
                            if n.name.is_empty() {
                                "Connected".into()
                            } else {
                                n.name
                            },
                            true,
                        )
                    })
                    .unwrap_or(("Offline".into(), false)),
                wifi_ssid: None,
                battery: None,
                user: crow_win32::session::display_name(),
            };
            quick_panel::snapshot(&path, state).map(|()| 0)
        }
    };
    match result {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::from(FAILED)
        }
    }
}

/// Whether the media session of `source` (an app user model ID; a program's name for most
/// that give themselves none) is this app's.
fn plays(app: &apps::App, source: &str) -> bool {
    let source = source.to_lowercase();
    let exe = app.path.as_deref().unwrap_or_default().to_lowercase();
    let name = exe.rsplit('\\').next().unwrap_or_default();
    let stem = name.trim_end_matches(".exe");
    source == name
        || source == stem
        || app
            .windows
            .iter()
            .any(|h| crow_win32::appid::of_window(*h).is_some_and(|id| id.to_lowercase() == source))
        || source.split_once('!').is_some_and(|(family, _)| {
            // A Store app: its package's folder is named as its family begins.
            let package = family.split('_').next().unwrap_or_default();
            !package.is_empty() && exe.contains(&format!("\\{package}_"))
        })
}

/// Creates the (hidden) window preview window and its mailbox.
fn create_preview() -> crow_win32::Result<(Window, WindowClass, preview::Mailbox)> {
    let class = WindowClass::register(PREVIEW_CLASS)?;
    let mailbox: preview::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "CrowShell previews".into(),
        kind: WindowKind::LayeredDock,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(
        &class,
        &opts,
        Box::new(preview::Preview::new(mailbox.clone())?),
    )?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// Creates the (hidden) context menu window and its mailbox.
fn create_menu() -> crow_win32::Result<(Window, WindowClass, menu::Mailbox)> {
    let class = WindowClass::register(MENU_CLASS)?;
    let mailbox: menu::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "CrowShell menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(menu::Menu::new(mailbox.clone())?))?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// Creates the (hidden) launcher window and starts loading the app list in the background.
fn create_launcher(dpi_now: u32) -> crow_win32::Result<(Window, WindowClass)> {
    let class = WindowClass::register(LAUNCHER_CLASS)?;
    let (handler, load) = launcher::Launcher::new()?;
    let opts = WindowOptions {
        title: "CrowShell launcher".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(handler))?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    load.start(window.win(), dpi_now);
    Ok((window, class))
}

/// The classic start menu, hidden.
fn create_classic(dock: Win) -> crow_win32::Result<(Window, WindowClass)> {
    let class = WindowClass::register(CLASSIC_CLASS)?;
    let opts = WindowOptions {
        title: "CrowShell start menu".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(classic::Classic::new(dock)?))?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class))
}

fn run(
    hide_taskbar: bool,
    await_explorer: bool,
    measure: Option<measure::Run>,
) -> crow_win32::Result<i32> {
    if measure.is_some() {
        crow_win32::window::keep_hidden();
    }
    let class = WindowClass::register(match measure {
        Some(_) => measure::CLASS,
        None => CLASS,
    })?;
    let opts = WindowOptions {
        title: "CrowShell dock".into(),
        kind: WindowKind::LayeredDock,
        width_dips: 200.0,
        height_dips: 64.0,
        no_redirection_bitmap: false,
    };
    trace::mark("apartment");
    let mut app = App::new(hide_taskbar)?;
    trace::mark("settings, factories, fonts");
    if measure.is_some() {
        // With other settings, to see what they cost.
        app.settings = snapshot_settings();
        app.shape = Shape::of(&app.settings);
    }
    app.measure = measure;
    app.awaiting = await_explorer;
    let window = Window::create(&class, &opts, Box::new(app))?;
    if let Err(e) = console::close_on_ctrl(window.win()) {
        eprintln!("Ctrl+C handler not installed: {e}");
    }
    window.show();
    trace::mark("window made");
    let code = msg::run_message_loop();
    drop(window);
    leave_a_desktop();
    Ok(code)
}

/// CrowShell's desktop is (still) there: its icons, or the windows for wallpaper apps, which
/// keep Explorer from becoming the shell.
fn own_desktop() -> bool {
    ["CrowShell.Desktop", "Progman"]
        .iter()
        .any(|c| Hwnd::find_by_class(c).is_some())
}

/// The user quit the dock: without Explorer nothing would be left on the screen, so Explorer is
/// started, once CrowShell's desktop is gone (it does not become the shell beside another).
fn leave_a_desktop() {
    let quit = QUIT.load(std::sync::atomic::Ordering::SeqCst);
    if !quit || crow_win32::taskbar::primary().is_some() {
        return;
    }
    for _ in 0..30 {
        if !own_desktop() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if let Err(e) = crow_win32::shell::start_explorer() {
        eprintln!("could not start Explorer: {e}");
    }
    // Until it is there, CrowShell's place is Explorer's (`signin::with_explorer`).
    for _ in 0..80 {
        if signin::is_shell() || crow_win32::taskbar::primary().is_some() {
            std::thread::sleep(std::time::Duration::from_millis(500));
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    stock_taskbar::repair();
}

/// The user's settings, with lines of `CROWSHELL_SNAPSHOT_SETTINGS` ("dock.edge = left&...")
/// in place of theirs.
fn snapshot_settings() -> Settings {
    let more = std::env::var("CROWSHELL_SNAPSHOT_SETTINGS").unwrap_or_default();
    let text = Settings::load().to_text() + &more.replace('&', "\n");
    Settings::parse(&text).0
}

/// The dpi of a snapshot: `CROWSHELL_SNAPSHOT_DPI`, or the system's.
pub(crate) fn snapshot_dpi() -> u32 {
    std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi)
}

/// `CROWSHELL_SNAPSHOT_SCREEN=1366x768`: a snapshot as on a screen of that size.
pub(crate) fn snapshot_screen() -> Option<(i32, i32)> {
    let v = std::env::var("CROWSHELL_SNAPSHOT_SCREEN").ok()?;
    let (w, h) = v.split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Renders what the dock would look like right now, over the wallpaper, with a tooltip on the
/// first app, and writes it to `path`. Needs no display: used to review the design.
fn snapshot(path: &str) -> crow_win32::Result<i32> {
    let mut mon = monitor::primary().ok_or_else(crow_win32::Error::empty)?;
    if let Some((w, h)) = snapshot_screen() {
        mon.monitor.right = mon.monitor.left + w;
        mon.monitor.bottom = mon.monitor.top + h;
    }
    // CROWSHELL_SNAPSHOT_DPI renders at another scale (for example 144 for 150 %) to review
    // crispness; geometry is then approximate, the drawing is exact.
    let d = snapshot_dpi();
    let settings = snapshot_settings();
    let shape = Shape::of(&settings);
    let d = shape.dpi(d);
    let mut dock = Dock::new()?;
    dock.look(&settings);
    dock.apps.pins = pins::load();
    // CROWSHELL_SNAPSHOT_ALONE=1: without the windows that are open, for pictures to show around.
    if std::env::var_os("CROWSHELL_SNAPSHOT_ALONE").is_none() {
        dock.list.resync();
        dock.list.foreground = crow_win32::hwnd::foreground();
    }
    if let Some(fg) = dock.list.foreground {
        dock.apps.touch(fg);
    }
    // CROWSHELL_SNAPSHOT_APPS=n: so many apps that aren't there.
    let many = std::env::var("CROWSHELL_SNAPSHOT_APPS").ok();
    if let Some(n) = many.and_then(|n| n.parse::<usize>().ok()) {
        dock.apps.pins = (0..n)
            .map(|i| pins::Pin {
                path: format!("C:\\None\\{i}.exe"),
                name: format!("App {i}"),
            })
            .collect();
    }
    dock.refresh_apps(d, None);
    dock.cal = Calendar::now(dock.seconds, &dock.bar).0;
    dock.volume = crow_win32::audio::peek();
    dock.media = crow_win32::media::peek();
    dock.network = crow_win32::network::current();
    if settings.pc_info {
        let a = crow_win32::procs::system_times();
        let counters = crow_win32::perf::Counters::open().ok();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let b = crow_win32::procs::system_times();
        let cpu = match (a, b) {
            (Some((ia, ba)), Some((ib, bb))) => {
                let (di, db) = ((ib - ia) as f32, (bb - ba) as f32);
                db / (di + db).max(1.0) * 100.0
            }
            _ => 0.0,
        };
        let ram = crow_win32::procs::memory().map_or(0.0, |m| {
            (m.total - m.available) as f32 / m.total as f32 * 100.0
        });
        let gpu = counters
            .as_ref()
            .and_then(|c| c.sample().gpu)
            .map(|g| g as f32);
        dock.pc = Some((cpu, ram, gpu));
    }

    // CROWSHELL_SNAPSHOT_DEMO=1: made-up batteries, speeds and so on.
    if std::env::var_os("CROWSHELL_SNAPSHOT_DEMO").is_some() {
        bar::demo(&mut dock);
    }

    let band = shape.edge_of(mon.monitor, dpi::to_px(shape.band(), d));
    // The switch as it is for that monitor now (or forced on with CROWSHELL_SNAPSHOT_HDR=1).
    let hdr = crow_win32::display::hdr_at_positions()
        .into_iter()
        .find(|(at, h)| *at == (mon.monitor.left, mon.monitor.top) && h.supported)
        .map(|(_, h)| h.enabled || std::env::var_os("CROWSHELL_SNAPSHOT_HDR").is_some());
    // CROWSHELL_SNAPSHOT_MARKS=1: made-up progress, badges, icons and a second language.
    if std::env::var_os("CROWSHELL_SNAPSHOT_MARKS").is_some() {
        let items = std::mem::take(&mut dock.apps.items);
        dock.marks.demo(&items, &dock.renderer);
        dock.apps.items = items;
        App::demo_tray(&mut dock);
        dock.language = Some((dock::utf16("EN"), "English (United States)".into()));
    }
    let l = dock.layout(shape.room(band, d), hdr);
    let rect = shape.window(band, l.len, d);
    let sigma = GLASS_BLUR * d as f32 / dpi::BASE_DPI as f32;
    let glass = Glass::build(&dock.renderer, None, mon, band, sigma, GLASS_SATURATION);
    // With room for the tooltip on the side of the screen's middle.
    let room = dpi::to_px(56.0, d);
    let area = match shape.edge {
        Edge::Bottom => PxRect {
            top: rect.top - room,
            ..rect
        },
        Edge::Top => PxRect {
            bottom: rect.bottom + room,
            ..rect
        },
        Edge::Left => PxRect {
            right: rect.right + 3 * room,
            ..rect
        },
        Edge::Right => PxRect {
            left: rect.left - 3 * room,
            ..rect
        },
    };
    let plain = Glass::build(&dock.renderer, None, mon, area, 0.0, 1.0);
    let bg = plain.and_then(|g| g.image(&dock.renderer, area, d));
    let glass_img = glass.and_then(|g| g.image(&dock.renderer, rect, d));

    // CROWSHELL_SNAPSHOT_HOVER=clock: the pointer is on the clock.
    let on_clock = std::env::var("CROWSHELL_SNAPSHOT_HOVER").is_ok_and(|v| v == "clock");
    let hover = if on_clock {
        Hit::Clock
    } else if l.apps.is_empty() {
        Hit::Start
    } else {
        Hit::App(0)
    };
    dock.hover = Some(hover);
    let tip = dock.tooltip_text(hover);
    let at = (
        dpi::to_dips(rect.left - area.left, d),
        dpi::to_dips(rect.top - area.top, d),
    );

    dock.renderer
        .snapshot(area.width() as u32, area.height() as u32, d, path, |c| {
            let (w, h) = c.size();
            match &bg {
                Some(img) => c.image(img, Rect::new(0.0, 0.0, w, h), 1.0),
                None => c.clear(crow_render::Color::rgba(40, 60, 90, 1.0)),
            }
            c.set_origin(at.0, at.1);
            dock.draw(c, shape, &l, glass_img.as_ref(), None);
            if let Some(text) = &tip {
                let anchor = l.rect_of(hover).unwrap_or(l.start);
                let (tw, th) = dock.tooltip_size(text);
                let spot = shape.spot(rect, anchor, d);
                let (x, y) = (
                    dpi::to_dips(spot.at.0 - rect.left, d),
                    dpi::to_dips(spot.at.1 - rect.top, d),
                );
                let (x, y) = match spot.edge {
                    Edge::Bottom => (x - tw / 2.0, y - th),
                    Edge::Top => (x - tw / 2.0, y),
                    Edge::Left => (x, y - th / 2.0),
                    Edge::Right => (x - tw, y - th / 2.0),
                };
                dock.draw_tooltip(c, text, Rect::new(x, y, tw, th));
            }
        })?;
    println!(
        "snapshot {path}: {}x{} px at {d} dpi, {} apps, glass {}",
        area.width(),
        area.height(),
        dock.apps.items.len(),
        if glass_img.is_some() { "on" } else { "off" }
    );
    Ok(0)
}

/// Clipboard history with the pins saved last time.
fn load_clip_history() -> clip_history::History {
    let mut h = clip_history::History::new();
    if let Some(text) = clip_panel::pins_path().and_then(|p| std::fs::read_to_string(p).ok()) {
        h.load_pins(&text);
    }
    h
}

/// What the dock is to say about something that did not open, and the program of CrowShell's
/// it offers in its place (with its command line).
static FAILURE: std::sync::Mutex<Option<(String, Option<String>)>> = std::sync::Mutex::new(None);

/// The "icon" of that banner when a click on it opens what is offered: no tray icon has it.
const OFFERED: u64 = 1 << 59;

/// What banners of things that did not open offer in their place. Each such banner has an icon
/// of its own: when the next comes, the banner tells that the one before went (not clicked),
/// and that takes nothing of what the next offers.
#[derive(Default)]
struct Offers {
    /// How many were offered (counted in the icons), and what the last one offers.
    n: u64,
    now: Option<(u64, String)>,
}

/// Where the count is in the icon: above the 32 bits that the banner's note is known by.
const OFFER_COUNT: u64 = 0xFFFF << 32;

impl Offers {
    /// A banner offers `what` (or nothing): the icon it is shown with.
    fn offer(&mut self, what: Option<String>) -> u64 {
        let Some(what) = what else {
            self.now = None;
            return 0;
        };
        self.n = (self.n + 1) & 0xFFFF;
        let icon = OFFERED | self.n << 32;
        self.now = Some((icon, what));
        icon
    }

    /// Whether a banner of this icon is one of these.
    fn is_one(icon: u64) -> bool {
        icon & !OFFER_COUNT == OFFERED
    }

    /// The banner of `icon` went, `clicked` or not: what is to be opened.
    fn gone(&mut self, icon: u64, clicked: bool) -> Option<String> {
        if self.now.as_ref().is_none_or(|(i, _)| *i != icon) {
            return None; // one before, whose offer is gone already
        }
        self.now.take().map(|(_, t)| t).filter(|_| clicked)
    }
}

/// Says in a banner that `what` (a program, file or address) could not be opened.
pub(crate) fn failed(what: &str, e: &crow_win32::Error) {
    eprintln!("could not open {what}: {e}");
    let needs_explorer = crow_win32::storeapps::is_needs_explorer(e);
    let there = |exe: &str| companion_path(exe).is_some();
    let said = not_opened(what, &e.message(), needs_explorer, there);
    if let Ok(mut f) = FAILURE.lock() {
        *f = Some(said);
    }
    if let Some(dock) = Hwnd::find_by_class(CLASS) {
        dock.post(NOT_OPENED, 0, 0);
    }
}

/// What the banner says of `what` that did not open, and CrowShell's program it offers: where
/// a Store app only Explorer opens is one of Windows' that CrowShell has its own of (Media
/// Player, Realtek's Audio Console), and that is `there`. (Pure; unit tested.)
fn not_opened(
    what: &str,
    message: &str,
    needs_explorer: bool,
    there: impl Fn(&str) -> bool,
) -> (String, Option<String>) {
    let known = crow_win32::storeapps::known(what);
    let app = what.strip_prefix("shell:AppsFolder").unwrap_or(what);
    let name = app.rsplit(['\\', '/']).find(|n| !n.is_empty());
    // A Store app's name ends in what Windows calls its entry: "Publisher.Name_id!App".
    let name = name.unwrap_or(app).split(['_', '!']).next().unwrap_or(app);
    let name = known.map_or(name, |k| k.name);
    let mut text = format!("{name}: {}", message.trim_end_matches(['.', ' ']));
    let ours = known.and_then(|k| k.ours);
    let ours = ours.filter(|o| needs_explorer && there(o.program));
    if let Some(o) = ours {
        text.push_str(&format!(". Click here for {} instead", o.name));
    }
    let ours = ours.map(|o| match o.args {
        "" => o.program.to_string(),
        args => format!("{} {args}", o.program),
    });
    (text, ours)
}

/// Starts a CrowShell app that ships next to `crowshell.exe` (Files, Tasks), or `fallback` (the
/// stock app) when it is missing.
pub(crate) fn open_companion(exe: &str, fallback: &str) -> crow_win32::Result<()> {
    open_companion_args(exe, fallback)
}

/// Like [`open_companion`], for "app.exe args" (a CrowShell app and its command line, such
/// as "crowshell-settings.exe bluetooth").
pub(crate) fn open_companion_args(target: &str, fallback: &str) -> crow_win32::Result<()> {
    let (t, f) = (target.to_string(), fallback.to_string());
    opening::later(target, move || open_companion_now(&t, &f))
}

/// The same, and waits for it.
fn open_companion_now(target: &str, fallback: &str) -> crow_win32::Result<()> {
    let (exe, args) = target.split_once(' ').unwrap_or((target, ""));
    match companion_path(exe) {
        Some(p) if args.is_empty() => crow_win32::shell::open(&p),
        Some(p) => crow_win32::shell::run(&p, args),
        None => crow_win32::shell::open(fallback),
    }
}

/// Starts the process that keeps the fans as set (or gives them back), when it is `needed`.
fn start_fans(needed: fn() -> bool) {
    if needed()
        && let Some(exe) = companion_path("crowshell-settings.exe")
        && let Err(e) = crow_fans::worker::start(&exe)
    {
        eprintln!("fans not started: {e}");
    }
}

/// Windows' own apps aren't in Start where CrowShell is all there is, unless the user wants
/// them.
fn hide_windows_apps(s: &Settings) {
    let alone = s.without_explorer || crow_win32::signin::is_shell();
    launcher::hide_windows(alone && !s.windows_apps);
}

/// Gadgets on USB screens (Thermalright's bar), when one is on in Settings: a process of its
/// own, which speaks to the screen; none of that is in the dock. First of all that is started
/// once the dock is seen, so that the screen shows them at once after the sign-in.
fn start_usb_screens() {
    if crow_config::usbscreen::wanted()
        && let Some(exe) = companion_path("crowshell-gadgets.exe")
        && let Err(e) = crow_win32::shell::run(&exe, "--usb-screen")
    {
        eprintln!("USB screens not started: {e}");
    }
}

/// A CrowShell app next to the dock's executable, when it is there.
pub(crate) fn companion_path(exe: &str) -> Option<String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join(exe)))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

fn overlap(a: PxRect, b: PxRect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// The display the dock should use for `choice`, falling back to the primary display (or the
/// first one) when the choice is not available, for example after a monitor was unplugged.
fn dock_monitor(
    all: &[(monitor::MonitorRects, bool)],
    choice: DockDisplay,
) -> Option<monitor::MonitorRects> {
    let primary = || {
        all.iter()
            .find(|(_, p)| *p)
            .or(all.first())
            .map(|(m, _)| *m)
    };
    match choice {
        DockDisplay::Primary => primary(),
        DockDisplay::Largest => all
            .iter()
            .max_by_key(|(m, _)| m.monitor.width() as i64 * m.monitor.height() as i64)
            .map(|(m, _)| *m),
        DockDisplay::Index(n) => all.get(n).map(|(m, _)| *m).or_else(primary),
    }
}

/// A background app's display name: the executable's description, else its first tooltip,
/// else the file name.
fn tray_name(a: &crow_win32::tray::TrayApp) -> String {
    crow_win32::process::file_description(&a.exe)
        .or_else(|| (!a.tooltip.is_empty()).then(|| a.tooltip.clone()))
        .unwrap_or_else(|| {
            std::path::Path::new(&a.exe)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
}

/// Processes running `exe` (full path, case-insensitive).
fn pids_of(exe: &str) -> std::collections::HashSet<u32> {
    let exe = exe.to_lowercase();
    crow_win32::procs::snapshot()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| crow_win32::process::image_path(e.pid).is_ok_and(|p| p.to_lowercase() == exe))
        .map(|e| e.pid)
        .collect()
}

/// Creates the (hidden) background apps panel window and its mailbox.
fn create_tray_panel() -> crow_win32::Result<(Window, WindowClass, tray_panel::Mailbox)> {
    let class = WindowClass::register(TRAY_CLASS)?;
    let mailbox: tray_panel::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "CrowShell background apps".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(
        &class,
        &opts,
        Box::new(tray_panel::Panel::new(mailbox.clone())?),
    )?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// A minute of PC history for the system monitor, plus the latest details.
#[derive(Default)]
struct PcHistory {
    cpu: std::collections::VecDeque<f32>,
    ram: std::collections::VecDeque<f32>,
    gpu: std::collections::VecDeque<f32>,
    down: std::collections::VecDeque<f32>,
    up: std::collections::VecDeque<f32>,
    cores: Vec<f32>,
    cpu_temp: Option<f32>,
    sensors: Option<crow_win32::nvidia::Sensors>,
    cpu_name: String,
    gpu_name: String,
}

impl PcHistory {
    fn push(&mut self, cpu: f32, ram: f32, gpu: Option<f32>, s: Option<&crow_win32::perf::Sample>) {
        let add = |q: &mut std::collections::VecDeque<f32>, v: f32| {
            if q.len() == PC_HISTORY {
                q.pop_front();
            }
            q.push_back(v);
        };
        add(&mut self.cpu, cpu);
        add(&mut self.ram, ram);
        add(&mut self.gpu, gpu.unwrap_or(0.0));
        add(&mut self.down, s.map_or(0.0, |s| s.net_down as f32));
        add(&mut self.up, s.map_or(0.0, |s| s.net_up as f32));
        if let Some(s) = s {
            self.cores = s.cores.iter().map(|v| *v as f32).collect();
        }
    }
}

/// The apps using the most memory (private bytes), grouped by executable name.
fn top_memory(n: usize) -> Vec<(String, usize, u64)> {
    let mut by: std::collections::HashMap<String, (String, usize, u64)> = Default::default();
    for e in crow_win32::procs::snapshot().unwrap_or_default() {
        if e.pid == 0 {
            continue;
        }
        let Some(st) = crow_win32::procs::stats(e.pid) else {
            continue;
        };
        let name = e.exe.trim_end_matches(".exe").to_string();
        let entry = by
            .entry(name.to_lowercase())
            .or_insert_with(|| (name, 0, 0));
        entry.1 += 1;
        entry.2 += st.private;
    }
    let mut v: Vec<_> = by.into_values().collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.2));
    v.truncate(n);
    v
}

/// Creates a hidden glass panel window with its mailbox (`make` builds the handler).
fn create_panel<H: WindowHandler + 'static, M: Default + Clone>(
    class_name: &str,
    title: &str,
    make: impl FnOnce(M) -> crow_render::Result<H>,
) -> crow_win32::Result<(Window, WindowClass, M)> {
    let class = WindowClass::register(class_name)?;
    let mailbox = M::default();
    let opts = WindowOptions {
        title: title.into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(make(mailbox.clone())?))?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// Notification banners: shown without taking the focus.
fn create_banner() -> crow_win32::Result<(Window, WindowClass, banner::Mailbox)> {
    let class = WindowClass::register(BANNER_CLASS)?;
    let opts = WindowOptions {
        title: "CrowShell notification".into(),
        kind: WindowKind::LayeredDock,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let mailbox = banner::Mailbox::default();
    let handler = banner::Banner::new(mailbox.clone())?;
    let window = Window::create(&class, &opts, Box::new(handler))?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// The volume and media pop-up: shown without taking the focus.
fn create_osd() -> crow_win32::Result<(Window, WindowClass, osd::Mailbox)> {
    let class = WindowClass::register(OSD_CLASS)?;
    let mailbox: osd::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "CrowShell volume".into(),
        kind: WindowKind::LayeredDock,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(osd::Osd::new(mailbox.clone())?))?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// The screenshot overlay: an opaque topmost popup that takes the keyboard.
fn create_snip() -> crow_win32::Result<(Window, WindowClass, snip::Mailbox)> {
    let class = WindowClass::register(SNIP_CLASS)?;
    let mailbox: snip::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "CrowShell screenshot".into(),
        kind: WindowKind::Popup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(&class, &opts, Box::new(snip::Snip::new(mailbox.clone())?))?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// The switcher shows without taking the focus (like the previews).
fn create_switcher() -> crow_win32::Result<(Window, WindowClass, switcher::Mailbox)> {
    let class = WindowClass::register(SWITCHER_CLASS)?;
    let mailbox: switcher::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "CrowShell switcher".into(),
        kind: WindowKind::LayeredDock,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(
        &class,
        &opts,
        Box::new(switcher::Switcher::new(mailbox.clone())?),
    )?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

fn create_monitor() -> crow_win32::Result<(Window, WindowClass, monitor_panel::Mailbox)> {
    let class = WindowClass::register(MONITOR_CLASS)?;
    let mailbox: monitor_panel::Mailbox = Default::default();
    let opts = WindowOptions {
        title: "CrowShell system monitor".into(),
        kind: WindowKind::LayeredPopup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let window = Window::create(
        &class,
        &opts,
        Box::new(monitor_panel::Panel::new(mailbox.clone())?),
    )?;
    window.win().hide_on_close(); // Alt+F4 hides it: it is made only once
    Ok((window, class, mailbox))
}

/// Renders the system monitor with live readings (about 8 seconds of samples).
fn snapshot_monitor(path: &str) -> crow_win32::Result<()> {
    let counters = crow_win32::perf::Counters::open()?;
    let nvml = crow_win32::nvidia::Nvml::open();
    let mut h = PcHistory {
        cpu_name: crow_win32::sysinfo::cpu().name,
        gpu_name: nvml.as_ref().map(|n| n.name.clone()).unwrap_or_default(),
        ..Default::default()
    };
    let mut prev = crow_win32::procs::system_times();
    for _ in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let s = counters.sample();
        let now = crow_win32::procs::system_times();
        let cpu = match (prev, now) {
            (Some((pi, pb)), Some((i, b))) => {
                let (di, db) = (i.saturating_sub(pi) as f32, b.saturating_sub(pb) as f32);
                if di + db > 0.0 {
                    db / (di + db) * 100.0
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        prev = now;
        let ram = crow_win32::procs::memory().map_or(0.0, |m| {
            (m.total - m.available) as f32 / m.total.max(1) as f32 * 100.0
        });
        h.push(cpu, ram, s.gpu.map(|g| g as f32), Some(&s));
        h.cpu_temp = s.thermal_c.map(|t| t as f32);
    }
    h.sensors = nvml.as_ref().map(|n| n.sample());
    let mem = crow_win32::procs::memory();
    let snap = monitor_panel::Snapshot {
        cpu: h.cpu.into(),
        ram: h.ram.into(),
        gpu: h.gpu.into(),
        down: h.down.into(),
        up: h.up.into(),
        cores: h.cores,
        cpu_name: h.cpu_name,
        cpu_temp: h.cpu_temp,
        ram_used: mem.map_or(0, |m| m.total - m.available),
        ram_total: mem.map_or(0, |m| m.total),
        gpu_name: h.gpu_name,
        sensors: h.sensors,
        top: top_memory(5),
        drives: crow_win32::files::drives()
            .into_iter()
            .filter_map(|d| Some((d.root, d.free?, d.total?)))
            .collect(),
    };
    monitor_panel::snapshot(path, snap)
}

/// Renders the background apps panel with the apps running now, for design review.
fn snapshot_tray(path: &str) -> crow_win32::Result<i32> {
    let r = crow_render::Renderer::new()?;
    let px = dpi::to_px(32.0, dpi::system_dpi()) as u32;
    let apps = crow_win32::tray::running()
        .iter()
        .map(|a| tray_panel::App {
            name: dock::utf16(&tray_name(a)),
            icon: crow_win32::icon::file_icon_sized(&a.exe, px)
                .and_then(|i| r.image_from_icon(&i).ok()),
        })
        .collect();
    tray_panel::snapshot(path, apps)
}

#[cfg(test)]
mod tests {
    /// Alt+F4 on a panel, or a program closing it, hides it: it is there to open again.
    #[test]
    fn closing_a_panel_hides_it() {
        use crow_win32::msg;
        let (window, _class, _) = super::create_panel("CrowShell.CloseTest", "Run", |mb| {
            super::run_box::RunBox::new(mb, None)
        })
        .unwrap();
        let win = window.win();
        win.set_rect_px(-32000, -32000, -31999, -31999); // never given pixels either
        for (id, wparam) in [(msg::WM_SYSCOMMAND, msg::SC_CLOSE), (msg::WM_CLOSE, 0)] {
            win.set_visible(true);
            win.post(id, wparam, 0);
            assert_eq!(msg::handle_waiting(), None);
            assert!(win.hwnd().is_window(), "{id:#x} destroyed it");
            assert!(!win.hwnd().is_visible());
        }
    }

    /// Two things that did not open, one after the other: the first banner goes when the second
    /// comes (the banner says so, not clicked), and a click on the second opens what it offers.
    #[test]
    fn the_next_banner_keeps_what_it_offers() {
        use super::Offers;
        let mut o = Offers::default();
        let first = o.offer(Some("crowshell-player.exe".into()));
        let second = o.offer(Some("crowshell-settings.exe sound".into()));
        assert!(Offers::is_one(first) && Offers::is_one(second));
        assert_eq!(o.gone(first, false), None);
        assert_eq!(
            o.gone(second, true).as_deref(),
            Some("crowshell-settings.exe sound")
        );
        // Once only, and nothing for a banner that offered nothing.
        assert_eq!(o.gone(second, true), None);
        let third = o.offer(Some("crowshell-photos.exe".into()));
        assert_eq!(o.offer(None), 0);
        assert_eq!(o.gone(third, true), None);
        assert!(!Offers::is_one(0) && !Offers::is_one(1 << 60));
    }

    #[test]
    fn what_did_not_open_is_said_with_what_crowshell_has() {
        use super::not_opened;
        let why = crow_win32::storeapps::NEEDS_EXPLORER;
        let all = |_: &str| true;
        let player = r"shell:AppsFolder\Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic";
        let (text, offer) = not_opened(player, why, true, all);
        assert_eq!(
            text,
            format!("Media Player: {why}. Click here for Player instead")
        );
        assert_eq!(offer.as_deref(), Some("crowshell-player.exe"));
        let audio = "RealtekSemiconductorCorp.RealtekAudioControl_dt26b99r8h8gj!App";
        let (_, offer) = not_opened(audio, why, true, all);
        assert_eq!(offer.as_deref(), Some("crowshell-settings.exe sound"));
        // Not there, or another trouble: nothing is offered.
        assert_eq!(not_opened(audio, why, true, |_| false).1, None);
        let (text, offer) = not_opened(player, "Access is denied.", false, all);
        assert_eq!((&*text, offer), ("Media Player: Access is denied", None));
        // The Store: why, and nothing in its place.
        let store = "Microsoft.WindowsStore_8wekyb3d8bbwe!App";
        let (text, offer) = not_opened(store, why, true, all);
        assert_eq!((text, offer), (format!("Microsoft Store: {why}"), None));
        // Others as before.
        let (text, _) = not_opened(r"shell:AppsFolder\Some.App_x!App", "No", true, all);
        assert_eq!(text, "Some.App: No");
        assert_eq!(not_opened(r"C:\a\b.exe", "No.", false, all).0, "b.exe: No");
    }

    #[test]
    fn startup_apps_start_once_and_only_without_explorer() {
        use super::should_start_apps;
        // Explorer is the shell: it starts them.
        assert!(!should_start_apps(true, None, Some(7)));
        // CrowShell is the shell, first time this sign-in.
        assert!(should_start_apps(false, None, Some(7)));
        assert!(should_start_apps(false, Some(6), Some(7)));
        // A restart of the supervisor in the same sign-in: not again.
        assert!(!should_start_apps(false, Some(7), Some(7)));
        // Unknown sign-in: don't guess.
        assert!(!should_start_apps(false, None, None));
    }

    #[test]
    fn supervisor_restarts_crashes_but_not_quits() {
        use super::{AfterExit, MAX_CRASHES};
        use std::time::{Duration, Instant};
        let after_exit = |code, crashes: &mut _, t| super::after_exit(code, false, crashes, t);
        let mut crashes = std::collections::VecDeque::new();
        let t0 = Instant::now();
        // The user signs out: no crash, however often.
        for code in [4, 0x4001_0004, 0xC000_026B_u32 as i32] {
            let after = after_exit(Some(code), &mut crashes, t0);
            assert_eq!(after, AfterExit::SignedOut);
        }
        for code in [Some(0xC000_0142_u32 as i32), Some(3), None] {
            let after = super::after_exit(code, true, &mut crashes, t0);
            assert_eq!(after, AfterExit::SignedOut);
        }
        let quit = super::after_exit(Some(0), true, &mut crashes, t0);
        assert_eq!(quit, AfterExit::Stop);
        assert!(crashes.is_empty());
        assert_eq!(after_exit(Some(0), &mut crashes, t0), AfterExit::Stop);
        assert_eq!(after_exit(Some(5), &mut crashes, t0), AfterExit::Stop);
        // Ended in Tasks.
        let mut ended = std::collections::VecDeque::new();
        assert_eq!(after_exit(Some(1), &mut ended, t0), AfterExit::Restart);
        // 0xC0000409 (abort) reads as a negative code.
        assert_eq!(
            after_exit(Some(-1073740791), &mut crashes, t0),
            AfterExit::Restart
        );
        assert_eq!(after_exit(None, &mut crashes, t0), AfterExit::Restart);
        assert_eq!(after_exit(Some(3), &mut crashes, t0), AfterExit::GiveUp);
        assert_eq!(crashes.len(), MAX_CRASHES);
        // Crashes far apart never give up.
        let mut crashes = std::collections::VecDeque::new();
        for i in 0..10u64 {
            let t = t0 + Duration::from_secs(i * 200);
            assert_eq!(after_exit(Some(3), &mut crashes, t), AfterExit::Restart);
        }
    }

    use super::*;

    fn mon(x: i32, w: i32, h: i32) -> monitor::MonitorRects {
        let r = PxRect {
            left: x,
            top: 0,
            right: x + w,
            bottom: h,
        };
        monitor::MonitorRects {
            monitor: r,
            work: r,
        }
    }

    #[test]
    fn dock_display_choices() {
        let all = vec![(mon(0, 1280, 1024), true), (mon(1280, 2560, 1440), false)];
        assert_eq!(
            dock_monitor(&all, DockDisplay::Primary)
                .unwrap()
                .monitor
                .left,
            0
        );
        assert_eq!(
            dock_monitor(&all, DockDisplay::Largest)
                .unwrap()
                .monitor
                .left,
            1280
        );
        assert_eq!(
            dock_monitor(&all, DockDisplay::Index(1))
                .unwrap()
                .monitor
                .left,
            1280
        );
        // A display that is gone falls back to the primary one.
        assert_eq!(
            dock_monitor(&all, DockDisplay::Index(5))
                .unwrap()
                .monitor
                .left,
            0
        );
        assert!(dock_monitor(&[], DockDisplay::Primary).is_none());
    }
}
