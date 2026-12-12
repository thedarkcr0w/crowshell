//! The launcher behind the dock's Start tile (spec §5: installed apps, fuzzy local search).
//!
//! A glass panel above the dock: a search field and a grid of every installed app, from the
//! shell's Applications folder (Start menu shortcuts and Store apps). Apps load on a worker
//! thread with its own COM apartment, so opening the panel never waits for shell I/O. Typing
//! filters with local fuzzy matching; Enter or a click starts the app; Esc, a click outside,
//! or the Start tile closes it.
//!
//! The panel is its own window with its own handler. The dock talks to it only by posting
//! [`TOGGLE`], never by calling into it, so neither handler can re-enter the other.
//!
//! The footer shows the user, Settings, File Explorer and a power button; the power row (lock,
//! sign out, sleep, restart, shut down) needs a second click, which is the confirmation.
//!
//! Typing also finds Windows Settings pages and CrowShell's apps (not listed under "All apps"),
//! and when nothing matches, Enter runs what was typed (a command, a path or a URL), like Win+R.
//! A sum ("12*7+3") shows its answer as the first tile; Enter copies it (`calc`).
//! From two characters on, matching files and folders follow the apps as tiles, with their
//! folder's name under them (`file_search`); Enter opens one, Ctrl+Enter opens its folder.
//! The first row's last tile searches the web (`start.web`, off at first), as does Enter where nothing matches and
//! nothing of that name can be run. What is used is found first ([`programs::Usage`]).
//!
//! Known gaps: no IME composition UI of our own (the default IME window is used), no pinned
//! apps, no recent items; the app list is read once at startup.

mod context;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Mutex, PoisonError};

use crate::opening;
use crow_config::{Edge, Settings};
use crow_render::kept::Sheet;
use crow_render::{
    Align, Canvas, Color, Frame, Image, LayeredSurface, Pixels, Rect, Renderer, TextStyle,
};
use crow_win32::monitor::{self, MonitorRects};
use crow_win32::msg::*;
use crow_win32::session;
use crow_win32::shell::{self, AppEntry};
use crow_win32::{Hwnd, Msg, PxRect, Win, WindowHandler, dpi};

use crate::app_list;
use crate::file_search;
use crate::glass::Glass;
use crate::place::Spot;
use crate::programs::{self, Usage};
use crate::search;
use crate::theme::*;

/// What the thread that reads the installed apps found.
enum Load {
    App(AppEntry),
    /// All that were there the last time: the list can be used.
    Known(Arc<Sheet>),
    /// All there are now, from their file (or not, should there be none).
    All(Arc<Sheet>),
    Read(Vec<AppEntry>),
    /// That was all.
    Done,
}

/// What the Start menu's folders were like when the apps were read ([`programs::stamp`]).
static SEEN: Mutex<Option<u64>> = Mutex::new(None);

/// Reads the installed apps, on a thread of its own.
fn read_apps(win: Win, px: u32, tx: &std::sync::mpsc::Sender<Load>, wait: std::time::Duration) {
    let _com = crow_win32::com::init_sta();
    let signed_in = crate::just_signed_in();
    let before = app_list::kept(px);
    if !wait.is_zero()
        && let Some(sheet) = &before
    {
        let _ = tx.send(Load::Known(sheet.clone()));
        win.post(APPS_READY, 0, 0);
        std::thread::sleep(wait);
    }
    let mut tries = if signed_in { 3 } else { 1 };
    let stamp = loop {
        let stamp = programs::stamp();
        let mut news = app_list::News::since(before.as_deref());
        let mut n = 0;
        let r = app_list::installed(px, |a| {
            n += 1;
            let show = before.is_none() && tx.send(Load::App(a.clone())).is_ok();
            if show && n % 24 == 1 {
                win.post(APPS_READY, 0, 0);
            }
            news.add(a);
        });
        let all = match r.map(|()| news.end()) {
            Ok(None) => break stamp,
            Ok(Some(all)) => Some(all),
            Err(e) => {
                eprintln!("app list unavailable: {e}");
                None
            }
        };
        if let Some(before) = before.as_ref().filter(|_| tries > 0) {
            let old = before.items().iter().map(|i| i.name.as_str());
            let new = all.iter().flatten().map(|a| a.parsing.as_str());
            if app_list::too_few(old, new) {
                eprintln!("the app list came out much too short; it is read again");
                tries -= 1;
                drop(all);
                std::thread::sleep(ONCE_MORE);
                continue;
            }
        }
        if let Some(all) = all {
            app_list::keep(px, &all);
            let kept = app_list::kept(px);
            let _ = tx.send(match kept.filter(|s| s.items().len() == all.len()) {
                Some(sheet) => Load::All(sheet),
                None => Load::Read(all),
            });
        }
        break stamp;
    };
    *SEEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(stamp);
    let _ = tx.send(Load::Done);
    win.post(APPS_READY, 0, 0);
}

/// Reads them again when a program came or went since.
fn read_news(win: Win, px: u32, tx: std::sync::mpsc::Sender<Load>) {
    let spawned = std::thread::Builder::new()
        .name("launcher-news".into())
        .spawn(move || {
            let seen = *SEEN.lock().unwrap_or_else(PoisonError::into_inner);
            if seen.is_some_and(|s| s != programs::stamp()) {
                // Not by the next opening as well, while this one reads.
                *SEEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
                read_apps(win, px, &tx, std::time::Duration::ZERO);
            }
        });
    if let Err(e) = spawned {
        eprintln!("app list: {e}");
    }
}

/// How long after the start the apps are read again, where those of the last time are known:
/// it takes a second of a whole processor, when others want it.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(4);
/// Right after the sign-in Windows may not know all of them yet.
const AGAIN_AT_SIGN_IN: std::time::Duration = std::time::Duration::from_secs(20);
/// Until they are read once more, when so many are missing that the list isn't believed.
const ONCE_MORE: std::time::Duration = std::time::Duration::from_secs(60);

fn again() -> std::time::Duration {
    match crate::just_signed_in() {
        true => AGAIN_AT_SIGN_IN,
        false => AGAIN,
    }
}

/// Posted by the dock: where the launcher opens ([`spot_params`]).
pub const TOGGLE: u32 = WM_APP + 20;
const APPS_READY: u32 = WM_APP + 21;
const FRAME: u32 = WM_APP + 22;
const FILES_READY: u32 = WM_APP + 23;
/// Posted by the dock: the wallpaper is another one.
pub const WALLPAPER: u32 = WM_APP + 24;

/// [`TOGGLE`]'s parameters for a place to open.
pub fn spot_params(s: Spot) -> (usize, isize) {
    let edge = Edge::ALL.iter().position(|e| *e == s.edge).unwrap_or(0);
    (s.at.1 as u32 as usize | edge << 32, s.at.0 as isize)
}

pub fn spot_of(wparam: usize, lparam: isize) -> Spot {
    Spot {
        at: (lparam as i32, wparam as u32 as i32),
        edge: Edge::ALL.get(wparam >> 32).copied().unwrap_or_default(),
    }
}

/// Files are searched once the query has this many characters.
const MIN_FILE_QUERY: usize = 2;

// Panel geometry, DIPs.
const COLS: usize = 6;
const PAD: f32 = 20.0;
const GAP: f32 = 4.0;
const TILE_W: f32 = 96.0;
const TILE_H: f32 = 92.0;
const APP_ICON: f32 = 40.0;
const SEARCH_H: f32 = 44.0;
const HEADER_H: f32 = 34.0;
const ROWS: usize = 4;
const PANEL_W: f32 = 2.0 * PAD + COLS as f32 * TILE_W + (COLS - 1) as f32 * GAP;
const GRID_Y: f32 = PAD + SEARCH_H + HEADER_H;
const GRID_H: f32 = ROWS as f32 * (TILE_H + GAP) - GAP;
const FOOTER_GAP: f32 = 12.0;
const FOOTER_H: f32 = 52.0;
const FOOTER_Y: f32 = GRID_Y + GRID_H + FOOTER_GAP;
const PANEL_H: f32 = FOOTER_Y + FOOTER_H + 8.0;
const FOOT_BTN: f32 = 38.0;
const PANEL_RADIUS: f32 = 20.0;
/// Shadow margins around the panel; small at the bottom so the shadow never covers the dock.
const M_SIDE: f32 = 28.0;
const M_BOTTOM: f32 = 10.0;
/// Space between the panel and the dock bar.
const ABOVE_BAR: f32 = 12.0;

const PANEL_TINT: Color = Color::rgba(28, 28, 32, 0.78);
const PANEL_BLUR: f32 = 30.0;

/// Document-like files in the Applications folder that the Start menu also lists but that are
/// not apps (help files, read-me files, folders of examples).
fn is_clutter(name: &str, parsing: &str) -> bool {
    if name.to_lowercase().starts_with("uninstall") {
        return true;
    }
    let p = parsing.to_lowercase();
    if !p.contains(":\\") {
        return false; // app user model ID or known-folder path: a real app
    }
    match p.rsplit_once('.') {
        Some((_, ext)) if !ext.contains('\\') => {
            !matches!(ext, "exe" | "lnk" | "msc" | "bat" | "cmd" | "appref-ms")
        }
        _ => true, // a folder
    }
}

/// Footer controls.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Foot {
    Settings,
    Explorer,
    Power,
    Back,
    Lock,
    SignOut,
    Sleep,
    Hibernate,
    Restart,
    ShutDown,
}

impl Foot {
    fn glyph(self) -> char {
        match self {
            Foot::Settings => '\u{E713}',
            Foot::Explorer => '\u{EC50}',
            Foot::Power | Foot::ShutDown => '\u{E7E8}',
            Foot::Back => '\u{E72B}',
            Foot::Lock => '\u{E72E}',
            Foot::SignOut => '\u{E748}',
            Foot::Sleep => '\u{E708}',
            Foot::Hibernate => '\u{E823}',
            Foot::Restart => '\u{E777}',
        }
    }

    fn label(self) -> &'static str {
        match self {
            Foot::Settings => "Settings",
            Foot::Explorer => "Files",
            Foot::Power => "Power",
            Foot::Back => "Back",
            Foot::Lock => "Lock",
            Foot::SignOut => "Sign out",
            Foot::Sleep => "Sleep",
            Foot::Hibernate => "Hibernate",
            Foot::Restart => "Restart",
            Foot::ShutDown => "Shut down",
        }
    }
}

const POWER_ROW: [Foot; 7] = [
    Foot::Back,
    Foot::Lock,
    Foot::SignOut,
    Foot::Sleep,
    Foot::Hibernate,
    Foot::Restart,
    Foot::ShutDown,
];

struct LApp {
    name: Vec<u16>,
    search_name: String,
    parsing: String,
    icon: Option<Image>,
    /// A Settings page or CrowShell app (found by typing only), drawn with this glyph.
    glyph: Option<char>,
    /// For files: the folder they are in, drawn small under the name (same-named files).
    folder: Option<Vec<u16>>,
    /// One of Windows' that CrowShell has its own of.
    windows: bool,
}

/// Windows' own apps aren't listed.
static HIDES: AtomicBool = AtomicBool::new(false);

/// Whether Start, the classic one as well, leaves out the apps of Windows' that CrowShell has
/// its own of. From the next time it opens, or something is typed.
pub fn hide_windows(on: bool) {
    HIDES.store(on, Ordering::Relaxed);
}

pub fn hides_windows() -> bool {
    HIDES.load(Ordering::Relaxed)
}

struct Styles {
    search: TextStyle,
    header: TextStyle,
    count: TextStyle,
    tile: TextStyle,
    tile_sub: TextStyle,
    empty: TextStyle,
    glyph: TextStyle,
    name: TextStyle,
    avatar: TextStyle,
    pill: TextStyle,
}

/// Settings pages (and CrowShell's apps) the launcher finds: name, extra words, glyph, target.
pub const PAGES: &[(&str, &str, char, &str)] = &[
    (
        "Display",
        "screen resolution scale monitor hdr",
        '\u{E7F4}',
        "crowshell:crowshell-settings.exe display",
    ),
    (
        "Sound",
        "audio volume speakers microphone output",
        '\u{E767}',
        "crowshell:crowshell-settings.exe sound",
    ),
    (
        "Bluetooth & devices",
        "bluetooth devices pair",
        '\u{E702}',
        "crowshell:crowshell-settings.exe bluetooth",
    ),
    (
        "Wi-Fi",
        "wifi wireless network",
        '\u{E701}',
        "crowshell:crowshell-settings.exe wifi",
    ),
    (
        "Night light",
        "night light blue light warm colors evening",
        '\u{E706}',
        "crowshell:crowshell-settings.exe nightlight",
    ),
    (
        "Devices & printers",
        "printers print queue scanner connected hardware",
        '\u{E749}',
        "crowshell:crowshell-settings.exe printers",
    ),
    (
        "Game controllers",
        "gamepad joystick test vibration",
        '\u{E7FC}',
        "crowshell:crowshell-settings.exe game-controllers",
    ),
    (
        "AutoPlay",
        "usb drive card plugged in eject safely remove",
        '\u{E88E}',
        "crowshell:crowshell-settings.exe autoplay",
    ),
    (
        "Fonts",
        "fonts typeface",
        '\u{E8D2}',
        "crowshell:crowshell-settings.exe fonts",
    ),
    (
        "Account",
        "account user sign-in lock",
        '\u{E77B}',
        "crowshell:crowshell-settings.exe account",
    ),
    (
        "Network & internet",
        "network ethernet internet vpn proxy",
        '\u{E839}',
        "crowshell:crowshell-settings.exe network",
    ),
    (
        "Personalization",
        "personalize wallpaper colors themes",
        '\u{E771}',
        "crowshell:crowshell-settings.exe personalization",
    ),
    (
        "Background",
        "wallpaper desktop picture",
        '\u{E91B}',
        "crowshell:crowshell-settings.exe personalization",
    ),
    (
        "Colors",
        "accent dark light mode",
        '\u{E790}',
        "crowshell:crowshell-settings.exe personalization",
    ),
    (
        "Installed apps",
        "apps uninstall programs features",
        '\u{E71D}',
        "crowshell:crowshell-settings.exe apps",
    ),
    (
        "Default apps",
        "defaults browser open with",
        '\u{E7AC}',
        "crowshell:crowshell-settings.exe default-apps",
    ),
    (
        "Startup apps",
        "startup login boot",
        '\u{E7B5}',
        "crowshell:crowshell-settings.exe startup",
    ),
    (
        "Your account",
        "account user profile sign-in",
        '\u{E77B}',
        "crowshell:crowshell-settings.exe account",
    ),
    (
        "Date & time",
        "date time clock timezone",
        '\u{E787}',
        "crowshell:crowshell-settings.exe date",
    ),
    (
        "Language & region",
        "language region keyboard layout locale",
        '\u{E775}',
        "crowshell:crowshell-settings.exe language",
    ),
    (
        "VPN & proxy",
        "vpn proxy private network tunnel",
        '\u{E705}',
        "crowshell:crowshell-settings.exe vpn",
    ),
    (
        "Accessibility",
        "ease of access narrator magnifier",
        '\u{E776}',
        "crowshell:crowshell-settings.exe accessibility",
    ),
    (
        "Privacy & security",
        "privacy permissions security",
        '\u{E72E}',
        "crowshell:crowshell-settings.exe privacy",
    ),
    (
        "Windows Update",
        "update upgrade patch",
        '\u{E895}',
        "crowshell:crowshell-settings.exe windows-update",
    ),
    (
        "Storage",
        "storage disk space cleanup",
        '\u{EDA2}',
        "crowshell:crowshell-settings.exe storage",
    ),
    (
        "Power & battery",
        "power sleep battery screen timeout",
        '\u{E945}',
        "crowshell:crowshell-settings.exe power",
    ),
    (
        "Mouse",
        "mouse pointer cursor",
        '\u{E962}',
        "crowshell:crowshell-settings.exe mouse",
    ),
    (
        "Keyboard and typing",
        "keyboard typing",
        '\u{E765}',
        "crowshell:crowshell-settings.exe mouse",
    ),
    (
        "Notifications",
        "notifications focus do not disturb",
        '\u{EA8F}',
        "crowshell:crowshell-settings.exe notifications",
    ),
    (
        "Background services",
        "services windows search sysmain telemetry memory",
        '\u{E9F5}',
        "crowshell:crowshell-settings.exe background",
    ),
    (
        "Aero-glass",
        "glass transparency blur see-through",
        '\u{E81E}',
        "crowshell:crowshell-settings.exe aero-glass",
    ),
    (
        "Themes",
        "theme look wallpaper sounds aero luna",
        '\u{E771}',
        "crowshell:crowshell-settings.exe themes",
    ),
    (
        "Screen saver",
        "screensaver lock idle",
        '\u{E7F4}',
        "crowshell:crowshell-settings.exe screensaver",
    ),
    (
        "Sounds",
        "sound scheme chime events",
        '\u{E767}',
        "crowshell:crowshell-settings.exe sounds",
    ),
    (
        "Mouse pointers",
        "cursor scheme size color",
        '\u{E962}',
        "crowshell:crowshell-settings.exe mouse-pointers",
    ),
    (
        "System properties",
        "computer name performance visual effects virtual memory page file sysdm",
        '\u{E770}',
        "crowshell:crowshell-settings.exe system-properties",
    ),
    (
        "Recovery",
        "system restore point safe mode advanced startup reset",
        '\u{E81C}',
        "crowshell:crowshell-settings.exe recovery",
    ),
    (
        "Troubleshooting",
        "fix repair internet sound sfc dism problem",
        '\u{E90F}',
        "crowshell:crowshell-settings.exe troubleshooting",
    ),
    (
        "Experience Index",
        "windows 7 rating score benchmark winsat",
        '\u{E9D9}',
        "crowshell:crowshell-settings.exe experience-index",
    ),
    (
        "Backup",
        "back up file history copy restore",
        '\u{EDA2}',
        "crowshell:crowshell-settings.exe backup",
    ),
    (
        "Game controllers",
        "gamepad joystick xbox joy",
        '\u{E7FC}',
        "crowshell:crowshell-settings.exe game-controllers",
    ),
    (
        "AutoPlay",
        "usb drive plugged in eject",
        '\u{E88E}',
        "crowshell:crowshell-settings.exe autoplay",
    ),
    (
        "Sharing",
        "network folders shared computers drives map",
        '\u{E902}',
        "crowshell:crowshell-settings.exe sharing",
    ),
    (
        "Remote Desktop",
        "rdp mstsc remote connection",
        '\u{E8AF}',
        "crowshell:crowshell-settings.exe remote-desktop",
    ),
    (
        "Windows features",
        "optional features turn on off hyper-v wsl",
        '\u{E74C}',
        "crowshell:crowshell-settings.exe windows-features",
    ),
    (
        "Lock screen",
        "lock picture spotlight sign-in",
        '\u{EE3F}',
        "crowshell:crowshell-settings.exe lock-screen",
    ),
    (
        "Desktop settings",
        "wallpaper fit icons color display",
        '\u{E91B}',
        "crowshell:crowshell-settings.exe desktop",
    ),
    (
        "Typing & clipboard",
        "spelling suggestions num lock copy history",
        '\u{E765}',
        "crowshell:crowshell-settings.exe typing",
    ),
    (
        "For developers",
        "developer mode sudo long paths terminal powershell",
        '\u{E943}',
        "crowshell:crowshell-settings.exe for-developers",
    ),
    (
        "Cameras & USB",
        "webcam usb",
        '\u{E722}',
        "crowshell:crowshell-settings.exe cameras",
    ),
    (
        "Search index",
        "indexing options windows search",
        '\u{E721}',
        "crowshell:crowshell-settings.exe search-index",
    ),
    (
        "Windows tools",
        "administrative control panel odbc policy",
        '\u{EC7A}',
        "crowshell:crowshell-settings.exe windows-tools",
    ),
    (
        "Older programs",
        "compatibility previous windows administrator dpi",
        '\u{E81C}',
        "crowshell:crowshell-settings.exe older-programs",
    ),
    (
        "Gaming & graphics",
        "game mode gpu preference",
        '\u{E7FC}',
        "crowshell:crowshell-settings.exe gaming",
    ),
    (
        "Users",
        "accounts people add administrator netplwiz",
        '\u{E716}',
        "crowshell:crowshell-settings.exe users",
    ),
    (
        "Saved passwords",
        "credential manager",
        '\u{E192}',
        "crowshell:crowshell-settings.exe saved-passwords",
    ),
    (
        "Virus protection",
        "defender antivirus scan windows security",
        '\u{EA18}',
        "crowshell:crowshell-settings.exe virus-protection",
    ),
    (
        "Firewall",
        "windows firewall rules allow app wf",
        '\u{E83D}',
        "crowshell:crowshell-settings.exe firewall",
    ),
    (
        "App permissions",
        "camera microphone location privacy",
        '\u{E8D7}',
        "crowshell:crowshell-settings.exe app-permissions",
    ),
    (
        "Drive encryption",
        "bitlocker",
        '\u{E8A7}',
        "crowshell:crowshell-settings.exe drive-encryption",
    ),
    (
        "Speech",
        "voices text to speech narrator",
        '\u{E720}',
        "crowshell:crowshell-settings.exe speech",
    ),
    (
        "Gadgets",
        "desktop gadgets widgets clock sticky notes calendar cpu meter crowshell",
        '\u{ECAA}',
        "crowshell:crowshell-gadgets.exe --gallery",
    ),
    (
        "Manage",
        "computer management mmc admin tools crowshell",
        '\u{E7F8}',
        "crowshell:crowshell-manage.exe",
    ),
    (
        "Device Manager",
        "devices drivers hardware devmgmt",
        '\u{E772}',
        "crowshell:crowshell-manage.exe devices",
    ),
    (
        "Event Viewer",
        "events log errors crash reliability eventvwr",
        '\u{E7BA}',
        "crowshell:crowshell-manage.exe events",
    ),
    (
        "Task Scheduler",
        "scheduled tasks taskschd",
        '\u{E823}',
        "crowshell:crowshell-manage.exe tasks",
    ),
    (
        "Disk Management",
        "disks partitions drive letter health smart diskmgmt",
        '\u{EDA2}',
        "crowshell:crowshell-manage.exe disks",
    ),
    (
        "Environment variables",
        "path env system properties",
        '\u{E756}',
        "crowshell:crowshell-manage.exe environment",
    ),
    (
        "Registry Editor",
        "regedit registry keys",
        '\u{E74C}',
        "crowshell:crowshell-manage.exe registry",
    ),
    (
        "Color picker",
        "color colour pick eyedropper hex rgb screen powertoys win+shift+c crowshell",
        '\u{EF3C}',
        "crowshell:crowshell-colors.exe --pick",
    ),
    (
        "Control Panel",
        "control panel classic",
        '\u{E713}',
        "crowshell:crowshell-settings.exe",
    ),
    (
        "Files",
        "file explorer folders crowshell",
        '\u{EC50}',
        "crowshell:crowshell-files.exe",
    ),
    (
        "Photos",
        "photos pictures images viewer crowshell",
        '\u{E91B}',
        "crowshell:crowshell-photos.exe",
    ),
    (
        "Tasks",
        "task manager processes crowshell",
        '\u{E9D9}',
        "crowshell:crowshell-tasks.exe",
    ),
    (
        "Terminal",
        "terminal powershell cmd command prompt console shell crowshell",
        '\u{E756}',
        "crowshell:crowshell-terminal.exe",
    ),
    (
        "CrowShell Settings",
        "settings crowshell dock",
        '\u{E713}',
        "crowshell:crowshell-settings.exe",
    ),
];

/// The launcher's state and drawing, shared by the window and `--snapshot-launcher`.
pub struct Model {
    pub renderer: Renderer,
    styles: Styles,
    apps: Vec<LApp>,
    pub loading: bool,
    query: String,
    /// Ctrl+A selected the whole query: typing or pasting replaces it, Backspace clears it.
    all_selected: bool,
    /// Indexes into `apps`, best first; files follow them in the grid.
    results: Vec<usize>,
    /// Files and folders matching the query, from the file search worker (`parsing` is
    /// `file:<path>`).
    files: Vec<LApp>,
    /// Why files cannot be searched (shown in the header instead of a count).
    files_note: Option<String>,
    /// The answer when the query is a sum: the first tile (`parsing` is `calc:<value>`).
    calc: Option<LApp>,
    /// Searches the web ([`Model::web_at`]; `parsing` is `web:<address>`).
    web: Option<LApp>,
    /// The page that does, with `%s` for what was typed; or empty.
    web_page: String,
    /// What was started how often.
    usage: Usage,
    selected: usize,
    hover: Option<usize>,
    scroll: f32,
    user: Vec<u16>,
    power_open: bool,
    /// This PC can hibernate, and that is on.
    hibernates: bool,
    foot_hover: Option<Foot>,
    /// The button at the foot Tab went to: framed, and what Enter and Space press.
    foot_key: Option<Foot>,
}

/// Where Tab goes among `n` buttons from `now` (`None`: the apps), or Shift+Tab: past
/// either end back to the apps. (Pure; unit tested.)
fn foot_step(now: Option<usize>, n: usize, back: bool) -> Option<usize> {
    match (now, back) {
        (None, false) => (n > 0).then_some(0),
        (None, true) => n.checked_sub(1),
        (Some(i), false) => Some(i + 1).filter(|i| *i < n),
        (Some(i), true) => i.checked_sub(1),
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Model {
    pub fn new() -> crow_render::Result<Self> {
        let renderer = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let styles = Styles {
            search: renderer.text_style(FONT, 15.0, N, Align::Leading)?,
            header: renderer.text_style(FONT, 12.0, S, Align::Leading)?,
            count: renderer.text_style(FONT, 11.0, N, Align::Trailing)?,
            tile: renderer.text_style(FONT, 11.0, N, Align::Center)?,
            tile_sub: renderer.text_style(FONT, 9.5, N, Align::Center)?,
            empty: renderer.text_style(FONT, 13.0, N, Align::Center)?,
            glyph: renderer.text_style(FONT_ICONS, 15.0, N, Align::Center)?,
            name: renderer.text_style(FONT, 12.5, S, Align::Leading)?,
            avatar: renderer.text_style(FONT, 13.0, S, Align::Center)?,
            pill: renderer.text_style(FONT, 11.5, N, Align::Leading)?,
        };
        let mut m = Self {
            renderer,
            styles,
            apps: Vec::new(),
            loading: true,
            query: String::new(),
            all_selected: false,
            results: Vec::new(),
            files: Vec::new(),
            files_note: None,
            calc: None,
            web: None,
            web_page: String::new(),
            usage: Usage::default(),
            selected: 0,
            hover: None,
            scroll: 0.0,
            user: utf16(&session::display_name()),
            power_open: false,
            hibernates: false,
            foot_hover: None,
            foot_key: None,
        };
        m.add_pages();
        Ok(m)
    }

    /// Footer controls and their rectangles (relative to the panel).
    fn footer(&self) -> Vec<(Foot, Rect)> {
        let y = FOOTER_Y + (FOOTER_H - FOOT_BTN) / 2.0;
        if self.power_open {
            let row = POWER_ROW.iter().copied();
            let row: Vec<Foot> = row
                .filter(|f| self.hibernates || *f != Foot::Hibernate)
                .collect();
            let room = PANEL_W - 2.0 * PAD - (row.len() as f32 - 1.0) * 6.0;
            // All as wide, unless there are so many that the longest word has no room then.
            let words = |f: &Foot| self.renderer.measure(&utf16(f.label()), &self.styles.pill);
            let mut widths: Vec<f32> = row.iter().map(words).collect();
            let left = (room - widths.iter().sum::<f32>()) / row.len() as f32;
            for w in &mut widths {
                *w = match self.hibernates {
                    true => *w + left,
                    false => room / row.len() as f32,
                };
            }
            let mut x = PAD;
            let place = |(f, w): (Foot, f32)| {
                let at = Rect::new(x, y, w, FOOT_BTN);
                x += w + 6.0;
                (f, at)
            };
            row.into_iter().zip(widths).map(place).collect()
        } else {
            [Foot::Settings, Foot::Explorer, Foot::Power]
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let x = PANEL_W - PAD - (3 - i) as f32 * (FOOT_BTN + 4.0) + 4.0;
                    (*f, Rect::new(x, y, FOOT_BTN, FOOT_BTN))
                })
                .collect()
        }
    }

    fn foot_at(&self, x: f32, y: f32) -> Option<Foot> {
        self.footer()
            .into_iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(f, _)| f)
    }

    /// These are all the apps there are: others are gone, and some may look different.
    fn replace(&mut self, all: Vec<(String, String, Option<Image>)>) {
        let there: std::collections::HashSet<&str> = all.iter().map(|a| a.1.as_str()).collect();
        self.apps
            .retain(|x| x.glyph.is_some() || there.contains(x.parsing.as_str()));
        for (name, parsing, icon) in all {
            let known = |x: &LApp| x.glyph.is_none() && x.parsing == parsing;
            if let Some(i) = self.apps.iter().position(known) {
                if self.apps[i].search_name != name.to_lowercase() || icon.is_some() {
                    self.apps.remove(i);
                } else {
                    continue;
                }
            }
            self.insert(name, parsing, icon);
        }
    }

    /// The apps of a file: their icons stay in it until they are drawn.
    fn of_sheet(sheet: &Arc<Sheet>) -> Vec<(String, String, Option<Image>)> {
        let app = |(i, held): (usize, &crow_render::kept::Held)| {
            let icon = Image::from_kept(sheet, i, Self::icon_dpi(held.width));
            (held.note.clone(), held.name.clone(), icon)
        };
        sheet.items().iter().enumerate().map(app).collect()
    }

    fn icon_dpi(width: u32) -> f32 {
        dpi::BASE_DPI as f32 * width as f32 / APP_ICON
    }

    /// An app that was read just now.
    fn read(&self, a: AppEntry) -> (String, String, Option<Image>) {
        let icon = a.icon.and_then(|b| {
            let pixels = Pixels {
                width: b.width,
                height: b.height,
                data: b.data,
            };
            let d = Self::icon_dpi(b.width);
            self.renderer.image_from_pixels(&pixels, d).ok()
        });
        (a.name, a.parsing, icon)
    }

    pub fn add(&mut self, a: AppEntry) {
        let (name, parsing, icon) = self.read(a);
        self.insert(name, parsing, icon);
    }

    fn insert(&mut self, name: String, parsing: String, icon: Option<Image>) {
        if is_clutter(&name, &parsing) || self.apps.iter().any(|x| x.parsing == parsing) {
            return;
        }
        let search_name = name.to_lowercase();
        let pos = self.apps.partition_point(|x| x.search_name < search_name);
        self.apps.insert(
            pos,
            LApp {
                name: utf16(&name),
                search_name,
                windows: crow_win32::instead::stands_for_app(&parsing),
                parsing,
                icon,
                glyph: None,
                folder: None,
            },
        );
    }

    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_string();
        // Until the worker answers, keep the files that still match, so tiles do not flash.
        let words = file_search::query_words(q);
        if q.trim().chars().count() < MIN_FILE_QUERY {
            self.files.clear();
            self.files_note = None;
        } else {
            self.files
                .retain(|f| file_search::contains_all(&String::from_utf16_lossy(&f.name), &words));
        }
        self.refilter();
    }

    /// Takes the worker's files for the current query.
    fn set_files(&mut self, r: file_search::Results) {
        if r.query != self.query {
            return; // an answer to an older query
        }
        self.files_note = r.unavailable;
        self.files = r
            .hits
            .into_iter()
            .map(|h| {
                let icon = h.icon.and_then(|b| {
                    self.renderer
                        .image_from_pixels(
                            &Pixels {
                                width: b.width,
                                height: b.height,
                                data: b.data,
                            },
                            dpi::BASE_DPI as f32 * b.width as f32 / APP_ICON,
                        )
                        .ok()
                });
                let folder = std::path::Path::new(&h.path)
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|n| utf16(&n.to_string_lossy()));
                LApp {
                    name: utf16(&h.name),
                    search_name: h.name.to_lowercase(),
                    parsing: format!("file:{}", h.path),
                    icon,
                    glyph: None,
                    folder,
                    windows: false,
                }
            })
            .collect();
    }

    /// Tiles in the grid: what was found, and the one to search the web with.
    fn count(&self) -> usize {
        self.found() + self.web.is_some() as usize
    }

    /// The answer to a sum, matching apps, then files.
    fn found(&self) -> usize {
        self.calc.is_some() as usize + self.results.len() + self.files.len()
    }

    fn item(&self, result: usize) -> Option<&LApp> {
        let result = match self.web_at() {
            Some(at) if at == result => return self.web.as_ref(),
            Some(at) if at < result => result - 1,
            _ => result,
        };
        let result = match &self.calc {
            Some(c) if result == 0 => return Some(c),
            Some(_) => result - 1,
            None => result,
        };
        match self.results.get(result) {
            Some(&i) => self.apps.get(i),
            None => self.files.get(result - self.results.len()),
        }
    }

    /// Where the tile to search the web with is: at the end of the first row, where it is
    /// seen, or after what was found.
    fn web_at(&self) -> Option<usize> {
        self.web.as_ref().map(|_| self.found().min(COLS - 1))
    }

    /// Settings pages and CrowShell's apps, found by typing (not shown under "All apps").
    fn add_pages(&mut self) {
        for (name, keywords, glyph, target) in PAGES {
            let pos = self
                .apps
                .partition_point(|x| x.search_name < name.to_lowercase());
            self.apps.insert(
                pos,
                LApp {
                    name: utf16(name),
                    search_name: format!("{} {}", name.to_lowercase(), keywords),
                    parsing: target.to_string(),
                    icon: None,
                    glyph: Some(*glyph),
                    folder: None,
                    windows: false,
                },
            );
        }
    }

    fn refilter(&mut self) {
        self.calc = crate::calc::eval(&self.query).map(|v| {
            let value = crate::calc::format(v);
            LApp {
                name: utf16(&format!("= {value}")),
                search_name: String::new(),
                parsing: format!("calc:{value}"),
                icon: None,
                glyph: Some('\u{E8EF}'),
                folder: Some(utf16("Enter copies it")),
                windows: false,
            }
        });
        let typed = !self.query.is_empty();
        let words = self.query.trim();
        let search = words.chars().count() >= MIN_FILE_QUERY && self.calc.is_none();
        self.web = (search && !self.web_page.is_empty()).then(|| LApp {
            name: utf16("Search the web"),
            search_name: String::new(),
            parsing: format!("web:{}", self.web_page.replace("%s", &encoded(words))),
            icon: None,
            glyph: Some('\u{E774}'),
            folder: Some(utf16(words)),
            windows: false,
        });
        let mut scored: Vec<(u32, usize)> = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, a)| (typed || a.glyph.is_none()) && !(a.windows && hides_windows()))
            .filter_map(|(i, a)| {
                let used = if typed {
                    self.usage.bonus(&a.parsing)
                } else {
                    0
                };
                search::score(&a.search_name, &self.query).map(|s| (s + used, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        self.results = scored.into_iter().map(|(_, i)| i).collect();
        self.selected = 0;
        self.hover = None;
        self.scroll = 0.0;
    }

    fn rows(&self) -> usize {
        self.count().div_ceil(COLS)
    }

    fn max_scroll(&self) -> f32 {
        (self.rows() as f32 * (TILE_H + GAP) - GAP - GRID_H).max(0.0)
    }

    /// Tile rectangle of result `i`, relative to the panel, before clipping to the grid.
    fn tile(&self, i: usize) -> Rect {
        let (row, col) = (i / COLS, i % COLS);
        Rect::new(
            PAD + col as f32 * (TILE_W + GAP),
            GRID_Y + row as f32 * (TILE_H + GAP) - self.scroll,
            TILE_W,
            TILE_H,
        )
    }

    fn tile_at(&self, x: f32, y: f32) -> Option<usize> {
        if !(GRID_Y..GRID_Y + GRID_H).contains(&y) {
            return None;
        }
        (0..self.count()).find(|&i| self.tile(i).contains(x, y))
    }

    fn scroll_into_view(&mut self, i: usize) {
        let t = self.tile(i);
        if t.y < GRID_Y {
            self.scroll -= GRID_Y - t.y;
        } else if t.bottom() > GRID_Y + GRID_H {
            self.scroll += t.bottom() - (GRID_Y + GRID_H);
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    fn move_selection(&mut self, delta: isize) {
        let n = self.count();
        if n == 0 {
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, n as isize - 1) as usize;
        self.selected = next;
        self.scroll_into_view(next);
    }

    fn parsing(&self, result: usize) -> Option<&str> {
        Some(&self.item(result)?.parsing)
    }

    fn draw_footer(&self, c: &mut Canvas<'_>, o: (f32, f32)) {
        let at = |r: Rect| r.offset(o.0, o.1);
        c.fill_rect(
            at(Rect::new(
                PAD,
                FOOTER_Y - FOOTER_GAP / 2.0,
                PANEL_W - 2.0 * PAD,
                1.0,
            )),
            BORDER.with_alpha(0.08),
        );
        if !self.power_open {
            // The user: avatar with initial, display name.
            let a = at(Rect::new(
                PAD + 2.0,
                FOOTER_Y + (FOOTER_H - 32.0) / 2.0,
                32.0,
                32.0,
            ));
            c.fill_round_rects_linear(
                &[a],
                16.0,
                (a.x, a.y),
                (a.right(), a.bottom()),
                START_LOGO_LIGHT,
                START_LOGO_DARK,
            );
            let initial: Vec<u16> = String::from_utf16_lossy(&self.user)
                .chars()
                .next()
                .map(|ch| ch.to_uppercase().collect::<String>())
                .unwrap_or_default()
                .encode_utf16()
                .collect();
            c.text(&initial, &self.styles.avatar, a, TEXT);
            c.text(
                &self.user,
                &self.styles.name,
                Rect::new(a.right() + 10.0, a.y, 260.0, a.h),
                TEXT,
            );
        }
        for (f, r) in self.footer() {
            let r = at(r);
            let hover = self.foot_hover == Some(f);
            if self.power_open {
                let bg = match (hover, f) {
                    (true, Foot::ShutDown | Foot::Restart) => RED.with_alpha(0.85),
                    (true, _) => CARD_HOVER,
                    _ => CARD,
                };
                c.fill_round_rect(r, 10.0, bg);
                let label = utf16(f.label());
                let lw = self.renderer.measure(&label, &self.styles.pill);
                let cw = 18.0 + 6.0 + lw;
                let x = r.x + ((r.w - cw) / 2.0).max(4.0);
                c.text(
                    &utf16(&f.glyph().to_string()),
                    &self.styles.glyph,
                    Rect::new(x, r.y, 18.0, r.h),
                    TEXT,
                );
                c.text(
                    &label,
                    &self.styles.pill,
                    Rect::new(x + 24.0, r.y, lw + 2.0, r.h),
                    TEXT,
                );
            } else {
                if hover {
                    c.fill_round_rect(r, 10.0, CARD_HOVER);
                }
                c.text(&utf16(&f.glyph().to_string()), &self.styles.glyph, r, TEXT);
            }
            if self.foot_key == Some(f) {
                crow_ui::stops::draw(c, r);
            }
        }
    }

    /// Draws the panel with its top-left corner at `o` (DIPs). `glass` covers the whole
    /// surface and is drawn at the canvas origin.
    pub fn draw(&self, c: &mut Canvas<'_>, o: (f32, f32), glass: Option<&Image>) {
        let panel = Rect::new(o.0, o.1, PANEL_W, PANEL_H);
        let glass = glass.filter(|_| c.glass().is_none());
        let dark = Color::rgba(0, 0, 0, 0.45);
        match glass {
            Some(_) => c.shadow_around(panel, PANEL_RADIUS, 8.0, 28.0, dark),
            None => c.shadow(panel, PANEL_RADIUS, 8.0, 28.0, dark),
        }
        match glass {
            Some(img) => {
                c.fill_round_rect_image(img, panel, PANEL_RADIUS);
                c.fill_round_rect(panel, PANEL_RADIUS, PANEL_TINT);
            }
            None => c.panel(panel, PANEL_RADIUS, SURFACE_SOLID),
        }
        c.fill_round_rect_vgradient(
            Rect::new(panel.x + 1.0, panel.y + 1.0, panel.w - 2.0, 80.0),
            PANEL_RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(panel.inset(0.5, 0.5), PANEL_RADIUS - 0.5, BORDER, 1.0);

        let at = |r: Rect| r.offset(o.0, o.1);

        // Search field.
        let field = at(Rect::new(PAD, PAD, PANEL_W - 2.0 * PAD, SEARCH_H));
        c.fill_round_rect(field, 12.0, CARD);
        c.stroke_round_rect(field.inset(0.5, 0.5), 11.5, BORDER.with_alpha(0.08), 1.0);
        let (gx, gy) = (field.x + 20.0, field.y + field.h / 2.0 - 1.0);
        c.stroke_ellipse(gx, gy, 6.0, 6.0, MUTED, 1.6);
        c.line((gx + 4.4, gy + 4.4), (gx + 8.5, gy + 8.5), MUTED, 1.8);
        let text_rect = Rect::new(field.x + 38.0, field.y, field.w - 50.0, field.h);
        if self.query.is_empty() {
            c.text(
                &utf16("Search apps and files"),
                &self.styles.search,
                text_rect.offset(3.0, 0.0), // beside the caret
                FAINT,
            );
            c.fill_rect(Rect::new(text_rect.x, field.y + 13.0, 1.5, 18.0), ACCENT);
        } else {
            let q = utf16(&self.query);
            let w = self
                .renderer
                .measure(&q, &self.styles.search)
                .min(text_rect.w);
            if self.all_selected {
                c.fill_round_rect(
                    Rect::new(text_rect.x - 2.0, field.y + 11.0, w + 4.0, 22.0),
                    4.0,
                    ACCENT.with_alpha(0.45),
                );
            }
            c.text(&q, &self.styles.search, text_rect, TEXT);
            if !self.all_selected {
                c.fill_rect(
                    Rect::new(text_rect.x + w + 1.0, field.y + 13.0, 1.5, 18.0),
                    ACCENT,
                );
            }
        }

        // Header.
        let header = at(Rect::new(
            PAD + 4.0,
            PAD + SEARCH_H,
            PANEL_W - 2.0 * PAD - 8.0,
            HEADER_H,
        ));
        let title = if self.query.is_empty() {
            "All apps".to_string()
        } else if self.found() == 0 && !self.loading && self.web.is_some() {
            let q = self.query.trim();
            format!("Press Enter to run \u{201C}{q}\u{201D}, or else to search the web")
        } else if self.found() == 0 && !self.loading {
            format!("Press Enter to run \u{201C}{}\u{201D}", self.query.trim())
        } else {
            "Best matches".to_string()
        };
        let title = title.as_str();
        c.text(&utf16(title), &self.styles.header, header, TEXT);
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let apps = plural(self.results.len(), "app", "apps");
        let count = if self.loading {
            format!("{} apps · loading", self.apps.len())
        } else if let Some(note) = &self.files_note {
            format!("{apps} · {note}")
        } else if !self.files.is_empty() {
            format!("{apps} · {}", plural(self.files.len(), "file", "files"))
        } else if self.results.is_empty() && self.count() > 0 {
            String::new() // only the answer to a sum
        } else {
            apps
        };
        c.text(&utf16(&count), &self.styles.count, header, MUTED);

        self.draw_footer(c, o);

        // Grid (only visible rows are drawn).
        let grid = at(Rect::new(PAD, GRID_Y, PANEL_W - 2.0 * PAD, GRID_H));
        if self.count() == 0 {
            let msg = if self.loading && self.apps.is_empty() {
                "Loading apps…"
            } else {
                "No apps match"
            };
            c.text(&utf16(msg), &self.styles.empty, grid, MUTED);
            return;
        }
        let first_row = (self.scroll / (TILE_H + GAP)) as usize;
        for i in first_row * COLS..((first_row + ROWS + 1) * COLS).min(self.count()) {
            let t = self.tile(i);
            if t.bottom() <= GRID_Y || t.y >= GRID_Y + GRID_H {
                continue;
            }
            let t = at(t);
            let Some(app) = self.item(i) else { continue };
            // While Tab is at the foot, Enter is not for the app.
            let selected = i == self.selected && self.foot_key.is_none();
            if self.hover == Some(i) {
                c.fill_round_rect(t, TILE_RADIUS, CARD_HOVER);
            } else if selected {
                c.fill_round_rect(t, TILE_RADIUS, CARD);
            }
            if selected {
                c.stroke_round_rect(
                    t.inset(0.5, 0.5),
                    TILE_RADIUS - 0.5,
                    ACCENT.with_alpha(0.7),
                    1.0,
                );
            }
            let ir = Rect::new(t.x + (t.w - APP_ICON) / 2.0, t.y + 12.0, APP_ICON, APP_ICON);
            match (&app.icon, app.glyph) {
                (Some(img), _) => c.image(img, ir, 1.0),
                (None, Some(g)) => {
                    c.fill_round_rect(ir, 10.0, ACCENT.with_alpha(0.22));
                    c.text(&utf16(&g.to_string()), &self.styles.glyph, ir, ACCENT);
                }
                (None, None) => c.fill_round_rect(ir, 10.0, CARD_HOVER),
            }
            c.text(
                &app.name,
                &self.styles.tile,
                Rect::new(t.x + 6.0, t.y + 58.0, t.w - 12.0, 22.0),
                TEXT,
            );
            if let Some(folder) = &app.folder {
                c.text(
                    folder,
                    &self.styles.tile_sub,
                    Rect::new(t.x + 6.0, t.y + 75.0, t.w - 12.0, 13.0),
                    FAINT,
                );
            }
        }
    }
}

/// The panel's window handler.
pub struct Launcher {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    model: Model,
    rx: Receiver<Load>,
    /// For those that read the apps again.
    news: std::sync::mpsc::Sender<Load>,
    files_tx: std::sync::mpsc::Sender<file_search::Request>,
    files_rx: Receiver<file_search::Results>,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    visible: bool,
    rect: Option<PxRect>,
    glass: Option<Image>,
    /// What that is taken from: where, at which DPI.
    behind: Option<((PxRect, u32), Glass)>,
    /// Nothing is typed, and everything is listed for that.
    fresh: bool,
    frame_pending: bool,
    tracking_leave: bool,
    pressed: Option<usize>,
    context: context::Context,
    /// Space pressed a button at the foot: its character is not typed.
    eat_space: bool,
}

impl Launcher {
    /// Creates the handler and starts loading apps for the window `win` will be. Call
    /// [`Launcher::start`] with the window once it exists.
    pub fn new() -> crow_render::Result<(Self, StartLoad)> {
        let (tx, rx) = channel();
        let (files_tx, files_requests) = channel();
        let (files_results, files_rx) = channel();
        Ok((
            Self {
                halves: Halves::default(),
                model: Model::new()?,
                rx,
                news: tx.clone(),
                files_tx,
                files_rx,
                surface: None,
                appear: Default::default(),
                visible: false,
                rect: None,
                glass: None,
                behind: None,
                fresh: false,
                frame_pending: false,
                tracking_leave: false,
                pressed: None,
                eat_space: false,
                context: Default::default(),
            },
            StartLoad {
                tx,
                files_requests,
                files_results,
            },
        ))
    }

    /// Sets the query and asks the file worker for matching files.
    fn set_query(&mut self, q: &str) {
        self.model.all_selected = false;
        self.model.set_query(q);
        if q.trim().chars().count() >= MIN_FILE_QUERY {
            let _ = self
                .files_tx
                .send(file_search::Request::Query(q.to_string()));
        }
    }

    /// Takes the file worker's answers; only one for the current query is kept.
    fn drain_files(&mut self) -> bool {
        let mut changed = false;
        while let Ok(r) = self.files_rx.try_recv() {
            if r.query == self.model.query {
                let (sel, scroll) = (self.model.selected, self.model.scroll);
                self.model.set_files(r);
                self.model.selected = sel.min(self.model.count().saturating_sub(1));
                self.model.scroll = scroll.min(self.model.max_scroll());
                changed = true;
            }
        }
        changed
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    /// Takes everything the worker produced so far. Also notices when it finished (the
    /// channel closes), even if its last notification was consumed by a nested loop.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.rx.try_recv() {
                Ok(l) => {
                    match l {
                        Load::App(a) => self.model.add(a),
                        Load::Known(sheet) => {
                            for (name, parsing, icon) in Model::of_sheet(&sheet) {
                                self.model.insert(name, parsing, icon);
                            }
                            self.model.loading = false;
                        }
                        Load::All(sheet) => self.model.replace(Model::of_sheet(&sheet)),
                        Load::Read(all) => {
                            let all = all.into_iter().map(|a| self.model.read(a)).collect();
                            self.model.replace(all);
                        }
                        Load::Done => self.model.loading = false,
                    }
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    changed |= self.model.loading;
                    self.model.loading = false;
                    break;
                }
            }
        }
        if changed {
            let (q, sel) = (self.model.query.clone(), self.model.selected);
            let scroll = self.model.scroll;
            self.model.set_query(&q);
            self.model.selected = sel.min(self.model.count().saturating_sub(1));
            self.model.scroll = scroll.min(self.model.max_scroll());
        }
        changed
    }

    /// The wallpaper behind it, blurred, while it is shown without Aero-glass.
    fn take_glass(&mut self, rect: PxRect, d: u32) {
        self.glass = None;
        if crow_render::glass::get().is_some() {
            return;
        }
        if self.behind.as_ref().is_none_or(|b| b.0 != (rect, d)) {
            let g = Self::glass(&self.model.renderer, rect, d);
            self.behind = g.map(|g| ((rect, d), g));
        }
        let (r, g) = (&self.model.renderer, self.behind.as_ref());
        self.glass = g.and_then(|(_, g)| g.image(r, rect, d));
    }

    /// Makes it ready on a thread, where it was shown last: the next time it is there at once.
    fn make_glass(&self, win: Win) {
        let (Some(rect), d) = (self.rect, win.dpi()) else {
            return;
        };
        if crow_render::glass::get().is_some() {
            return;
        }
        let make = move || {
            let _com = crow_win32::com::init_sta();
            if let Ok(r) = Renderer::new() {
                Self::glass(&r, rect, d);
            }
        };
        if let Err(e) = std::thread::Builder::new().name("glass".into()).spawn(make) {
            eprintln!("launcher: {e}");
        }
    }

    fn glass(renderer: &Renderer, rect: PxRect, d: u32) -> Option<Glass> {
        let middle = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        let mon: MonitorRects =
            monitor::containing(middle.0, middle.1).or_else(monitor::primary)?;
        let sigma = PANEL_BLUR * d as f32 / dpi::BASE_DPI as f32;
        let whose = Some("-launcher");
        Glass::build(renderer, whose, mon, rect, sigma, GLASS_SATURATION)
    }

    fn show(&mut self, win: Win, spot: Spot) {
        let d = spot.fit(win, PANEL_W, PANEL_H + ABOVE_BAR);
        let w = dpi::to_px(PANEL_W + 2.0 * M_SIDE, d);
        let h = dpi::to_px(PANEL_H + 2.0 * M_SIDE, d);
        let mut rect = spot.window(w, h, dpi::to_px(M_SIDE, d));
        rect.bottom -= dpi::to_px(M_SIDE - M_BOTTOM, d);
        let away = dpi::to_px(ABOVE_BAR - crate::place::GAP, d);
        let (dx, dy) = match spot.edge {
            Edge::Bottom => (0, -away),
            Edge::Top => (0, away),
            Edge::Left => (away, 0),
            Edge::Right => (-away, 0),
        };
        rect = PxRect {
            left: rect.left + dx,
            top: rect.top + dy,
            right: rect.right + dx,
            bottom: rect.bottom + dy,
        };
        self.take_glass(rect, d);
        self.rect = Some(rect);
        self.drain();
        self.model.web_page = web_page();
        self.model.usage = Usage::of_launcher();
        let _ = self.files_tx.send(file_search::Request::Refresh);
        let px = dpi::to_px(APP_ICON, d).max(16) as u32;
        read_news(win, px, self.news.clone());
        if !self.fresh {
            self.set_query("");
        }
        self.fresh = false;
        self.model.power_open = false;
        self.model.foot_hover = None;
        self.model.foot_key = None;
        self.visible = true;
        self.appear.begin(win, spot.edge);
        self.render(win); // draw before showing, so the first frame is complete
        if !win.show_and_activate() {
            eprintln!("launcher activation refused (foreground lock)");
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            self.pressed = None;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            self.glass = None;
            // The pictures stay in their file until they are drawn again.
            for icon in self.model.apps.iter().filter_map(|a| a.icon.as_ref()) {
                icon.release();
            }
            self.model.files = Vec::new();
            // As it opens: so it need not be worked out then.
            self.set_query("");
            self.fresh = true;
        }
    }

    fn render(&mut self, win: Win) {
        self.frame_pending = false;
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        let surface = self.surface.get_or_insert_with(|| LayeredSurface::new(win));
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let model = &self.model;
        let glass = self.glass.as_ref();
        let r = surface.draw(&model.renderer, rect, win.dpi(), |c| {
            model.draw(c, (M_SIDE, M_SIDE), glass);
        });
        match r {
            // The glass went with the device.
            Ok(Frame::DeviceLost) => {
                self.take_glass(rect, win.dpi());
                self.request_frame(win);
            }
            Ok(_) => {}
            Err(e) => eprintln!("launcher draw failed: {e}"),
        }
    }

    /// Tab and Shift+Tab go to the buttons at the foot (and back to the apps past either
    /// end), as in Windows' Start; there Enter and Space press them, the arrows go along and
    /// Esc goes back. Whether the key was one of these.
    fn foot_key(&mut self, win: Win, k: u16) -> bool {
        let shift = key_down(VK_SHIFT);
        let row: Vec<Foot> = self.model.footer().into_iter().map(|f| f.0).collect();
        let now = self
            .model
            .foot_key
            .and_then(|f| row.iter().position(|r| *r == f));
        let to = match now {
            _ if k == VK_TAB.0 && !key_down(VK_CONTROL) => foot_step(now, row.len(), shift),
            None => return false,
            Some(i) if k == VK_RIGHT.0 => Some((i + 1).min(row.len() - 1)),
            Some(i) if k == VK_LEFT.0 => Some(i.saturating_sub(1)),
            Some(i) if k == VK_RETURN.0 || k == 0x20 => {
                let f = row[i];
                self.eat_space = k == 0x20;
                self.footer_action(win, f);
                // On to what came of it: the power row, or the power button again.
                self.model.foot_key = match f {
                    Foot::Power => self.model.footer().first().map(|f| f.0),
                    Foot::Back => Some(Foot::Power),
                    _ => None,
                };
                self.request_frame(win);
                return true;
            }
            Some(_) if k == VK_ESCAPE.0 && self.model.power_open => {
                self.model.power_open = false;
                self.model.foot_key = Some(Foot::Power);
                self.request_frame(win);
                return true;
            }
            Some(_) if (0x10..=0x12).contains(&k) => return false,
            Some(_) => {
                // Back to the apps: the key is theirs.
                self.model.foot_key = None;
                self.request_frame(win);
                return false;
            }
        };
        self.model.foot_key = to.and_then(|i| row.get(i).copied());
        self.request_frame(win);
        true
    }

    fn footer_action(&mut self, win: Win, f: Foot) {
        let result = match f {
            Foot::Power => {
                self.model.power_open = true;
                self.model.hibernates = crow_win32::power::can().hibernate;
                self.request_frame(win);
                return;
            }
            Foot::Back => {
                self.model.power_open = false;
                self.request_frame(win);
                return;
            }
            Foot::Settings => {
                self.hide(win);
                crate::open_companion("crowshell-settings.exe", "ms-settings:")
            }
            Foot::Explorer => {
                self.hide(win);
                crate::open_companion("crowshell-files.exe", "explorer.exe")
            }
            Foot::Lock => {
                self.hide(win);
                session::lock()
            }
            Foot::SignOut => {
                self.hide(win);
                session::sign_out()
            }
            Foot::Sleep => {
                self.hide(win);
                session::sleep()
            }
            Foot::Hibernate => {
                self.hide(win);
                session::hibernate()
            }
            Foot::Restart => {
                self.hide(win);
                session::restart()
            }
            Foot::ShutDown => {
                self.hide(win);
                session::shut_down()
            }
        };
        if let Err(e) = result {
            eprintln!("{}: {e}", f.label());
        }
    }

    fn launch(&mut self, win: Win, result: usize) {
        if let Some(p) = self.model.parsing(result).map(str::to_string) {
            self.hide(win);
            if let Some(value) = p.strip_prefix("calc:") {
                if let Err(e) = crow_win32::clipboard::set_text(win, value) {
                    eprintln!("could not copy {value}: {e}");
                }
                return;
            }
            if !["file:", "web:"].iter().any(|k| p.starts_with(k)) {
                self.model.usage.count_in_launcher(&p);
            }
            let r = if let Some(path) = p.strip_prefix("file:") {
                opening::open(path)
            } else if let Some(page) = p.strip_prefix("web:") {
                opening::open(page)
            } else if let Some(uri) = p.strip_prefix("uri:") {
                opening::open(uri)
            } else if let Some(exe) = p.strip_prefix("crowshell:") {
                crate::open_companion_args(exe, "ms-settings:")
            } else {
                opening::open_app(&p)
            };
            if let Err(e) = r {
                crate::failed(&p, &e);
            }
        }
    }

    /// Ctrl+Shift+Enter: starts a program as an administrator (Windows asks). Anything else
    /// opens as usual.
    fn launch_as_admin(&mut self, win: Win, result: usize) {
        let what = match self.model.parsing(result) {
            Some(p) if p.starts_with("file:") && p.to_lowercase().ends_with(".exe") => {
                p["file:".len()..].to_string()
            }
            Some(p)
                if ["file:", "uri:", "calc:", "crowshell:", "web:"]
                    .iter()
                    .any(|k| p.starts_with(k)) =>
            {
                return self.launch(win, result);
            }
            Some(p) => shell::app_target(p),
            None => return,
        };
        self.hide(win);
        if let Err(e) = opening::run_as(&what, "") {
            crate::failed(&what, &e);
        }
    }

    /// Ctrl+Enter on a file: opens its folder in Files (or File Explorer).
    fn reveal(&mut self, win: Win, result: usize) {
        let Some(path) = self
            .model
            .parsing(result)
            .and_then(|p| p.strip_prefix("file:"))
            .map(str::to_string)
        else {
            return self.launch(win, result);
        };
        self.hide(win);
        let dir = std::path::Path::new(&path)
            .parent()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or(path);
        let r = match crate::companion_path("crowshell-files.exe") {
            // A trailing backslash ("C:\") would escape the closing quote: double it.
            Some(files) if dir.ends_with('\\') => opening::run(&files, &format!("\"{dir}\\\"")),
            Some(files) => opening::run(&files, &format!("\"{dir}\"")),
            None => opening::open(&dir),
        };
        if let Err(e) = r {
            eprintln!("could not show {dir}: {e}");
        }
    }

    /// Enter with no match: runs what was typed, like Win+R (a URL or path opens; otherwise
    /// the first word is the program and the rest its arguments).
    /// Puts the query on the clipboard; false when there is nothing to copy or it failed.
    fn copy_query(&self, win: Win) -> bool {
        if self.model.query.is_empty() {
            return false;
        }
        match crow_win32::clipboard::set_text(win, &self.model.query) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("could not copy the search: {e}");
                false
            }
        }
    }

    fn run_query(&mut self, win: Win) {
        let q = self.model.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        let page = self.model.web.as_ref().map(|w| w.parsing.clone());
        self.hide(win);
        let expanded = crow_win32::startup::expand_env(&q);
        let r = opening::later(&q, move || {
            let run = if expanded.contains("://") || std::path::Path::new(&expanded).exists() {
                shell::open(&expanded)
            } else {
                let (program, args) = crow_win32::installed::split_command(&expanded);
                shell::run(&program, &args)
            };
            // Nothing of that name: the web may know it.
            let unknown = run.as_ref().is_err_and(not_found) && !expanded.contains(['\\', ':']);
            match page.as_deref().and_then(|p| p.strip_prefix("web:")) {
                Some(page) if unknown => shell::open(page),
                _ => run,
            }
        });
        if let Err(e) = r {
            crate::failed(&q, &e);
        }
    }

    fn context_of_selected(&mut self, win: Win) {
        let i = self.model.selected;
        if let Some(at) = self.middle_of(win, i) {
            self.context(win, i, at);
        }
    }

    fn panel_point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d) - M_SIDE, dpi::to_dips(y, d) - M_SIDE)
    }
}

/// Starts the app worker once the launcher window exists (it needs the window to notify).
pub struct StartLoad {
    tx: std::sync::mpsc::Sender<Load>,
    files_requests: Receiver<file_search::Request>,
    files_results: std::sync::mpsc::Sender<file_search::Results>,
}

impl StartLoad {
    pub fn start(self, win: Win, dpi_now: u32) {
        let px = dpi::to_px(APP_ICON, dpi_now).max(16) as u32;
        file_search::start(
            win,
            FILES_READY,
            px,
            self.files_requests,
            self.files_results,
        );
        let tx = self.tx;
        let spawned = std::thread::Builder::new()
            .name("launcher-apps".into())
            .spawn(move || read_apps(win, px, &tx, again()));
        if let Err(e) = spawned {
            eprintln!("could not start the app worker: {e}");
        }
    }
}

impl WindowHandler for Launcher {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => {
                self.hide(win);
                Some(0)
            }
            TOGGLE => {
                if self.visible {
                    self.hide(win);
                } else {
                    self.show(win, spot_of(m.wparam, m.lparam));
                }
                Some(0)
            }
            WALLPAPER => {
                self.behind = None;
                self.make_glass(win);
                Some(0)
            }
            FILES_READY => {
                if self.drain_files() {
                    self.request_frame(win);
                }
                Some(0)
            }
            APPS_READY => {
                if self.drain() {
                    self.request_frame(win);
                }
                Some(0)
            }
            FRAME => {
                self.render(win);
                Some(0)
            }
            context::FOUND => {
                self.context_found(win);
                Some(0)
            }
            crow_ui::menu::PICKED => {
                self.context_picked(win, m.wparam);
                Some(0)
            }
            WM_TIMER if m.wparam == context::TIMER => {
                self.watch_context(win);
                Some(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = self.panel_point(win, &m);
                if let (Some(i), Some(at)) = (self.model.tile_at(x, y), monitor::cursor()) {
                    self.model.selected = i;
                    self.request_frame(win);
                    self.context(win, i, at);
                }
                Some(0)
            }
            WM_SYSKEYDOWN if m.vkey() == VK_F10.0 && key_down(VK_SHIFT) => {
                self.context_of_selected(win);
                Some(0)
            }
            WM_TIMER if m.wparam == crate::appear::TIMER => {
                self.appear.tick(win, self.surface.as_mut());
                Some(0)
            }
            WM_PAINT => {
                win.paint(|| ());
                Some(0)
            }
            WM_ACTIVATE => {
                if (m.wparam & 0xFFFF) as u32 != WA_INACTIVE {
                    self.context.closed();
                } else if !self.context.is_menu(Hwnd::from_param(m.lparam as usize)) {
                    self.hide(win);
                }
                None
            }
            WM_CHAR if std::mem::take(&mut self.eat_space) && m.wparam == 0x20 => Some(0),
            WM_CHAR => {
                let ch = m.wparam as u32;
                let all = self.model.all_selected;
                // What typing edits: nothing when the whole query is selected (it is replaced).
                let mut q = if all {
                    String::new()
                } else {
                    self.model.query.clone()
                };
                match ch {
                    0x01 => {
                        // Ctrl+A
                        if !self.model.query.is_empty() && !all {
                            self.model.all_selected = true;
                            self.request_frame(win);
                        }
                        return Some(0);
                    }
                    0x03 => {
                        // Ctrl+C: the field has no partial selection, so the whole query.
                        self.copy_query(win);
                        return Some(0);
                    }
                    0x18 => {
                        // Ctrl+X
                        if self.copy_query(win) {
                            q.clear();
                        } else {
                            return Some(0);
                        }
                    }
                    0x16 => {
                        // Ctrl+V
                        q.push_str(&pasted(win));
                    }
                    0x08 if !all => {
                        q.pop();
                    }
                    0x7F if !all => {
                        // Ctrl+Backspace: delete the last word.
                        let t = q.trim_end().len();
                        q.truncate(t);
                        let cut = q.rfind(' ').map_or(0, |i| i + 1);
                        q.truncate(cut);
                    }
                    0x08 | 0x7F => {} // the selected query is deleted
                    c if c >= 0x20 => {
                        if let Some(c) = char::from_u32(c) {
                            q.push(c);
                        }
                    }
                    _ => return Some(0), // Enter, Esc and other controls come as WM_KEYDOWN
                }
                if q != self.model.query || all {
                    self.set_query(&q);
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_KEYDOWN if self.foot_key(win, m.vkey()) => Some(0),
            WM_KEYDOWN => {
                let k = m.vkey();
                if k == VK_INSERT.0 && key_down(VK_SHIFT) {
                    // Shift+Insert pastes, as in Windows' own text fields.
                    let base = if self.model.all_selected {
                        String::new()
                    } else {
                        self.model.query.clone()
                    };
                    let q = base + &pasted(win);
                    self.set_query(&q);
                } else if k == VK_INSERT.0 && key_down(VK_CONTROL) {
                    self.copy_query(win);
                    return Some(0);
                } else if k == VK_ESCAPE.0 {
                    if self.model.power_open {
                        self.model.power_open = false;
                    } else if self.model.query.is_empty() {
                        self.hide(win);
                    } else {
                        self.set_query("");
                        self.request_frame(win);
                    }
                } else if k == VK_RETURN.0 {
                    if self.model.found() == 0 {
                        self.run_query(win);
                        return Some(0);
                    }
                    let sel = self.model.selected;
                    if key_down(VK_CONTROL) && key_down(VK_SHIFT) {
                        self.launch_as_admin(win, sel);
                    } else if key_down(VK_CONTROL) {
                        self.reveal(win, sel);
                    } else {
                        self.launch(win, sel);
                    }
                } else if k == VK_APPS.0 {
                    self.context_of_selected(win);
                } else if k == VK_RIGHT.0 {
                    self.model.move_selection(1);
                } else if k == VK_LEFT.0 {
                    self.model.move_selection(-1);
                } else if k == VK_DOWN.0 {
                    self.model.move_selection(COLS as isize);
                } else if k == VK_UP.0 {
                    self.model.move_selection(-(COLS as isize));
                } else if k == VK_NEXT.0 {
                    self.model.move_selection((COLS * ROWS) as isize);
                } else if k == VK_PRIOR.0 {
                    self.model.move_selection(-((COLS * ROWS) as isize));
                } else {
                    return None;
                }
                self.request_frame(win);
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking_leave {
                    win.track_mouse_leave();
                    self.tracking_leave = true;
                }
                let (x, y) = self.panel_point(win, &m);
                let hover = self.model.tile_at(x, y);
                let foot = self.model.foot_at(x, y);
                if hover != self.model.hover || foot != self.model.foot_hover {
                    self.model.hover = hover;
                    self.model.foot_hover = foot;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                let had =
                    self.model.hover.take().is_some() | self.model.foot_hover.take().is_some();
                if had {
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_MOUSEWHEEL => {
                let notches = m.wheel_delta() as f32 / 120.0;
                let next = (self.model.scroll
                    - crow_win32::wheel::by(notches, TILE_H + GAP, GRID_H + GAP))
                .clamp(0.0, self.model.max_scroll());
                if next != self.model.scroll {
                    self.model.scroll = next;
                    self.model.hover = None;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.panel_point(win, &m);
                self.pressed = self.model.tile_at(x, y);
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.panel_point(win, &m);
                if let Some(f) = self.model.foot_at(x, y) {
                    self.pressed = None;
                    self.footer_action(win, f);
                    return Some(0);
                }
                let hit = self.model.tile_at(x, y);
                let same = hit.is_some() && hit == self.pressed.take();
                if let Some(i) = hit.filter(|_| same) {
                    // As with Enter.
                    if key_down(VK_CONTROL) && key_down(VK_SHIFT) {
                        self.launch_as_admin(win, i);
                    } else {
                        self.launch(win, i);
                    }
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the launcher over the wallpaper to a PNG (reads the app list synchronously).
pub fn snapshot(path: &str, query: &str) -> crow_win32::Result<i32> {
    let mon = monitor::primary().ok_or_else(crow_win32::Error::empty)?;
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let mut model = Model::new()?;
    let px = dpi::to_px(APP_ICON, d).max(16) as u32;
    // CROWSHELL_SNAPSHOT_ALONE=Files=C:\...exe;...: these apps only, for pictures to show around.
    match std::env::var("CROWSHELL_SNAPSHOT_ALONE") {
        Ok(list) => {
            for (name, exe) in list.split(';').filter_map(|a| a.split_once('=')) {
                model.add(AppEntry {
                    name: name.into(),
                    parsing: exe.into(),
                    icon: crow_win32::files::icon(exe, px),
                });
            }
        }
        // CROWSHELL_SNAPSHOT_WITHOUT=word: not the apps with it in their name.
        Err(_) => {
            let without = std::env::var("CROWSHELL_SNAPSHOT_WITHOUT").unwrap_or_default();
            app_list::everything(px, |a| {
                if without.is_empty() || !a.name.contains(&without) {
                    model.add(a);
                }
            })?;
        }
    }
    model.loading = false;
    model.web_page = web_page();
    model.set_query(query);
    if query.trim().chars().count() >= MIN_FILE_QUERY {
        let (hits, unavailable) = file_search::search_now(query, px);
        model.set_files(file_search::Results {
            query: query.to_string(),
            hits,
            unavailable,
        });
    }
    if model.results.len() > 2 {
        model.hover = Some(2);
    }
    if std::env::var_os("CROWSHELL_SNAPSHOT_POWER").is_some() {
        model.power_open = true;
        // CROWSHELL_SNAPSHOT_POWER=hibernate: as where Windows can.
        model.hibernates =
            std::env::var("CROWSHELL_SNAPSHOT_POWER").is_ok_and(|v| v == "hibernate");
        model.foot_hover = Some(Foot::Restart);
    }
    // CROWSHELL_SNAPSHOT_TABS=n: Tab pressed so many times.
    let tabs = std::env::var("CROWSHELL_SNAPSHOT_TABS").ok();
    if let Some(n) = tabs.and_then(|v| v.parse::<usize>().ok()) {
        let row = model.footer();
        model.foot_key = n.checked_sub(1).and_then(|i| row.get(i)).map(|f| f.0);
    }
    let w = dpi::to_px(PANEL_W + 2.0 * M_SIDE, d);
    let h = dpi::to_px(PANEL_H + M_SIDE + M_BOTTOM, d);
    let rect = PxRect {
        left: mon.monitor.left + (mon.monitor.width() - w) / 2,
        top: mon.work.bottom - dpi::to_px(BAR_H + 2.0 * EDGE, d) - h,
        right: mon.monitor.left + (mon.monitor.width() - w) / 2 + w,
        bottom: mon.work.bottom - dpi::to_px(BAR_H + 2.0 * EDGE, d),
    };
    let sigma = PANEL_BLUR * d as f32 / dpi::BASE_DPI as f32;
    let glass = |sigma, saturation| {
        Glass::build(&model.renderer, None, mon, rect, sigma, saturation)?.image(
            &model.renderer,
            rect,
            d,
        )
    };
    let (glass, bg) = (glass(sigma, GLASS_SATURATION), glass(0.0, 1.0));
    model
        .renderer
        .snapshot(rect.width() as u32, rect.height() as u32, d, path, |c| {
            let (cw, ch) = c.size();
            if let Some(bg) = &bg {
                c.image(bg, Rect::new(0.0, 0.0, cw, ch), 1.0);
            }
            model.draw(c, (M_SIDE, M_SIDE), glass.as_ref());
        })?;
    println!(
        "launcher snapshot {path}: {} apps, {} shown, {} files",
        model.apps.len(),
        model.results.len(),
        model.files.len()
    );
    Ok(0)
}

/// The page to search the web with; empty where the user doesn't want to.
fn web_page() -> String {
    let s = Settings::load();
    if s.web { s.web_page } else { String::new() }
}

/// Whether something didn't start because there is nothing of that name.
fn not_found(e: &crow_win32::Error) -> bool {
    const FILE_NOT_FOUND: u32 = 0x8007_0002;
    const PATH_NOT_FOUND: u32 = 0x8007_0003;
    [FILE_NOT_FOUND, PATH_NOT_FOUND].contains(&(e.code().0 as u32))
}

/// Words as a part of a web address. (Pure; unit tested.)
fn encoded(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    for b in words.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Clipboard text as one line for the search field: line breaks and tabs become spaces.
fn pasted(win: Win) -> String {
    crow_win32::clipboard::get_text(win)
        .map(|t| one_line(&t))
        .unwrap_or_default()
}

fn one_line(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for ch in t.trim_matches(|c: char| c == '\r' || c == '\n').chars() {
        match ch {
            '\r' => {}
            '\n' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Model, encoded, foot_step, one_line};
    use crow_win32::shell::AppEntry;

    #[test]
    fn tab_goes_along_the_foot_and_back_to_the_apps() {
        assert_eq!(foot_step(None, 3, false), Some(0));
        assert_eq!(foot_step(Some(0), 3, false), Some(1));
        assert_eq!(foot_step(Some(2), 3, false), None);
        assert_eq!(foot_step(None, 3, true), Some(2));
        assert_eq!(foot_step(Some(0), 3, true), None);
        assert_eq!(foot_step(None, 0, false), None);
        assert_eq!(foot_step(None, 0, true), None);
    }

    #[test]
    fn words_in_an_address() {
        assert_eq!(encoded("a&b=c d"), "a%26b%3Dc%20d");
        assert_eq!(encoded("h\u{E9}"), "h%C3%A9");
        assert_eq!(encoded("\" & calc.exe"), "%22%20%26%20calc.exe");
    }

    #[test]
    fn what_is_used_is_found_first_and_the_web_last() {
        let mut m = Model::new().unwrap();
        for name in ["Codec Guide", "Visual Studio Code"] {
            m.add(AppEntry {
                name: name.into(),
                parsing: name.into(),
                icon: None,
            });
        }
        m.set_query("code");
        assert_eq!(m.parsing(0), Some("Codec Guide"));
        assert_eq!(m.parsing(m.count()), None);
        for _ in 0..10 {
            m.usage.bump("Visual Studio Code", 1);
        }
        m.web_page = "https://example.com/?q=%s".into();
        m.set_query("code");
        assert_eq!(m.parsing(0), Some("Visual Studio Code"));
        let at = m.web_at().unwrap();
        assert_eq!(m.parsing(at), Some("web:https://example.com/?q=code"));
        // Every tile is there once.
        let all: std::collections::HashSet<_> = (0..m.count()).map(|i| m.parsing(i)).collect();
        assert!(all.len() == m.count() && !all.contains(&None));
        // A sum, or a single letter, isn't looked for on the web.
        for q in ["c", "1+1", ""] {
            m.set_query(q);
            assert!(m.web.is_none(), "{q}");
        }
        m.set_query("zzqqxx");
        assert_eq!((m.found(), m.count()), (0, 1));
        assert!(m.parsing(0).is_some_and(|p| p.starts_with("web:")));
    }

    #[test]
    fn pasted_text_becomes_one_line() {
        assert_eq!(one_line("notepad\r\n"), "notepad");
        assert_eq!(one_line("a\r\nb\tc"), "a b c");
        assert_eq!(one_line("x\u{7}y"), "xy");
    }
}
