//! CrowShell Settings (spec §8): this PC's settings and the shell's own, on pages of our own.
//! Windows' Settings and most of Control Panel need Explorer, which CrowShell runs without: no
//! page links to them. What only they can do is said where it would be.
//!
//! - **System**: what this PC is (Windows edition and build, device name, processor, memory,
//!   graphics, motherboard and BIOS, displays with their model names, drives), "Copy specs".
//! - **Display**: the displays as arranged; resolution, refresh rate, orientation, how more
//!   than one is used, main display and HDR, with a 15-second "Keep these display settings?"
//!   countdown that goes back to the old setting unless kept. Scale is read only (no
//!   documented API sets it).
//! - **Night light**, **Aero-glass** (`lists.rs`).
//! - **Apps**: installed programs from the Uninstall registry keys and Store apps, searchable
//!   and sortable, removed behind a second click.
//! - **Startup apps**: what starts at sign-in, each with a switch.
//! - **Default apps**: the app that opens links and kinds of files from CrowShell, and
//!   Windows' own default beside it (never written).
//! - **Sound**: output and input devices (default, for calls, format) and the apps playing,
//!   each with a level slider and mute.
//! - **Sounds**: the sound of each of Windows' events, sound schemes, and the sounds the
//!   dock plays (signing in, notifications).
//! - **Notifications**: do not disturb, how long banners stay, which apps show them.
//! - **Mouse & keyboard**: primary button, pointer speed, enhance pointer precision, wheel
//!   scrolling, scrolling inactive windows, double-click speed, key repeat delay and rate.
//! - **Bluetooth & devices**: Bluetooth on or off, adding a device (with its PIN), paired
//!   devices with their connection state, Remove (two clicks).
//! - **Printers**: default, queue, test page, properties, adding and removing.
//! - **Wi-Fi**: the radio, networks in range with signal and security, Connect (saved
//!   networks at once, new and hidden ones with the password typed here), Disconnect, Forget.
//! - **Network**: adapters with their details, DNS servers, renewing addresses.
//! - **VPN & proxy**: VPN connections (connect, add, remove), the proxy.
//! - **Power**: status and power actions, power plan, screen and sleep timeouts, what the
//!   power buttons and the lid do, what saves power.
//! - **Storage**: drives and how full they are; cleanup of temporary files (older than a day)
//!   and crash dumps, Recycle Bin and Downloads sizes (measured and cleaned on a worker).
//! - **Personalization**: light or dark mode for apps and for Windows, transparency, accent
//!   color, a wallpaper grid (a click applies it to every monitor), themes.
//! - **Desktop**: how pictures are placed, the color behind them, one for each display, the
//!   icons of Windows' own, what windows do when a display goes. **Lock screen**.
//! - **Typing & clipboard**: spelling, suggestions, Num Lock, the keys that change the
//!   keyboard, what is remembered of what was copied.
//! - **For developers**, **Cameras & USB**, **Search index**, **Windows tools** (Control
//!   Panel's that few people need), **Older programs** (compatibility).
//! - **Lighting**: the PC's RGB lights, all together or one device at a time (`lighting_page`).
//! - **Fonts**.
//! - **Accessibility**: text size, Magnifier, Narrator and the on-screen keyboard, Sticky,
//!   Filter and Toggle keys and their shortcuts, animation effects, underlined access keys.
//! - **Account**: password and name of this account, the others on this PC.
//! - **Date & time**: the time now, setting it, the time zone and daylight saving.
//! - **Language & region**: date, time and number formats, keyboards.
//! - **Privacy & security**: antivirus, firewall, what Windows may learn.
//! - **Windows Update**: updates waiting, installing them with their progress, the history
//!   (Windows Update Agent, on a worker).
//! - **Background**: Windows' services that few people need, each with a switch.
//! - **Dock**: which display it lives on, whether it replaces the Windows taskbar, tooltips and
//!   window previews. Saved to the user's settings file on every change; the running dock is
//!   told to re-read it (registered message `CrowShell.SettingsChanged`).
//! - **Agents**: the PC helper, a language model that answers questions about this PC: on or
//!   off, the model that suits this PC, installing it, or one on another PC (`agents_page`).
//! - **About**.
//!
//! What needs an administrator (a service, the clock, updates, DNS, startup apps of everyone)
//! is done by this program run elevated for that one thing (`--service` and the like), with
//! Windows' UAC prompt.
//!
//! ```text
//! crowshell-settings                    # open the window
//! crowshell-settings bluetooth          # open it on a page (any section name: display,
//!                                       # sound, network, windows-update, ...); an open
//!                                       # Settings window switches to it instead
//! crowshell-settings --lighting         # no window: keeps the RGB lights as set, until
//!                                       # lighting is turned off (crow_lighting::worker)
//! crowshell-settings --lighting-devices # prints the devices with lights; only reads
//! crowshell-settings --fans             # no window: keeps the fans as set, until everything
//!                                       # is automatic (crow_fans::worker)
//! crowshell-settings --fans-off         # gives every fan back to the BIOS and the driver
//! crowshell-settings --fans-list        # prints the fans and temperatures; only reads
//! crowshell-settings --snapshot out.png # render offscreen (CROWSHELL_SNAPSHOT_SECTION=wifi)
//! crowshell-settings --check-updates    # no window: asks GitHub for a newer CrowShell when the
//!                                       # daily check is on and due, and tells the dock (the
//!                                       # dock starts it; `updater`)
//! crowshell-settings --install-update <package> <log>  # no window: runs the package's
//!                                       # install.ps1 (started through WMI by About)
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod about_page;
mod access_page;
mod account_page;
mod agents_page;
mod apps_page;
mod autoplay_page;
mod background_page;
mod backup;
mod backup_page;
mod bcd;
mod bluetooth_page;
mod cameras_page;
mod chimes;
mod cleanup;
mod compat_page;
mod computer_page;
mod defaults_page;
mod defender_page;
mod desktop_page;
mod developer_page;
mod display_more;
mod display_page;
mod dock_items;
mod dock_page;
mod elevate;
mod encryption_page;
mod errands;
mod fans_page;
mod features_page;
mod firewall_page;
mod fonts_page;
mod gamepads_page;
mod gaming_page;
mod glass_page;
mod icons;
mod identify;
mod index_page;
mod input_page;
mod job;
mod keyboard_page;
mod lighting_page;
mod lighting_pictures;
mod lists;
mod lock_page;
mod multitask_page;
mod nav;
mod net_admin;
mod network_page;
mod notes_page;
mod owned;
mod page;
mod passwords_page;
mod peripherals_page;
mod permissions_page;
mod personal_page;
mod plan_maker;
mod plan_model;
mod plans_page;
mod pointer_art;
mod pointers_page;
mod power_more;
mod power_page;
mod print_views;
mod printers_page;
mod privacy_page;
mod rating_page;
mod recovery_page;
mod region_page;
mod remote_page;
mod report;
mod saver_page;
mod search;
mod sharing_page;
mod sign_in;
mod sound_more;
mod sound_page;
mod sounds_page;
mod speech_page;
mod startup_page;
mod storage_more;
mod storage_page;
mod system;
mod terminal_page;
mod theme_file;
mod themes;
mod themes_page;
mod tiles;
mod time_page;
mod tools_page;
mod trouble_page;
mod typing_page;
mod update_page;
mod updater;
mod usbscreen_boot;
mod usbscreen_editor;
mod usbscreen_page;
mod users_page;
mod vpn_page;
mod when;
mod wifi_page;
mod windows_names;

use nav::NAV;
use std::process::ExitCode;

use crow_render::{Align, Backend, Canvas, Color, Frame, Rect, Renderer, Surface, TextStyle};
use crow_theme::window::{BASE_OPAQUE, CARD, CARD_HOVER, SIDEBAR_TINT};
use crow_theme::{ACCENT, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT};
use crow_ui::{doing, stops, table};
use crow_win32::dwm;
use crow_win32::msg::{self, *};
use crow_win32::{Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, console, dpi};

const CLASS: &str = "CrowShell.Settings";
const CHECK_CLASS: &str = "CrowShell.Check.Settings";
/// Where what went wrong after the window was closed is kept for the next one.
const WORD: &str = "settings";
const DOCK_CLASS: &str = "CrowShell.Dock";

/// The window is no smaller.
const LEAST: (f32, f32) = (800.0, 460.0);
const SIDEBAR_W: f32 = 220.0;
const PAD: f32 = 28.0;
const NAV_ROW: f32 = 34.0;
/// Where the list of sections starts, under the search box.
const NAV_Y: f32 = 94.0;
/// The part of the window's top it is dragged by.
const TITLE_H: f32 = 44.0;
const FOUND_ROW: f32 = 46.0;

const SECTIONS: [(char, &str); 66] = [
    ('\u{E7F8}', "System"),
    ('\u{E7F4}', "Display"),
    ('\u{E706}', "Night light"),
    ('\u{E71D}', "Apps"),
    ('\u{E7B5}', "Startup apps"),
    ('\u{E7AC}', "Default apps"),
    ('\u{E767}', "Sound"),
    ('\u{E8D6}', "Sounds"),
    ('\u{EA8F}', "Notifications"),
    ('\u{E962}', "Mouse & keyboard"),
    ('\u{E8B0}', "Mouse pointers"),
    ('\u{E702}', "Bluetooth & devices"),
    ('\u{E749}', "Devices & printers"),
    ('\u{E701}', "Wi-Fi"),
    ('\u{E839}', "Network"),
    ('\u{E705}', "VPN & proxy"),
    ('\u{E945}', "Power"),
    ('\u{EDA2}', "Storage"),
    ('\u{E771}', "Personalization"),
    ('\u{E790}', "Themes"),
    ('\u{E708}', "Screen saver"),
    ('\u{EA80}', "Lighting"),
    ('\u{E81E}', "Aero-glass"),
    ('\u{E8D2}', "Fonts"),
    ('\u{E776}', "Accessibility"),
    ('\u{E77B}', "Account"),
    ('\u{E787}', "Date & time"),
    ('\u{E775}', "Language & region"),
    ('\u{E72E}', "Privacy & security"),
    ('\u{E895}', "Windows Update"),
    ('\u{E9F5}', "Background"),
    ('\u{E75B}', "Dock"),
    ('\u{E946}', "About"),
    ('\u{E770}', "System properties"),
    ('\u{EDA2}', "Backup"),
    ('\u{E81C}', "Recovery"),
    ('\u{E90F}', "Troubleshooting"),
    ('\u{E9D9}', "Experience Index"),
    ('\u{E7FC}', "Game controllers"),
    ('\u{E88E}', "AutoPlay"),
    ('\u{E902}', "Sharing"),
    ('\u{E8AF}', "Remote Desktop"),
    ('\u{E74C}', "Windows features"),
    ('\u{E7FC}', "Gaming & graphics"),
    ('\u{E716}', "Users"),
    ('\u{E192}', "Saved passwords"),
    ('\u{EA18}', "Virus protection"),
    ('\u{E83D}', "Firewall"),
    ('\u{E8D7}', "App permissions"),
    ('\u{E8A7}', "Drive encryption"),
    ('\u{E720}', "Speech"),
    ('\u{E9F3}', "Fans"),
    ('\u{E765}', "Your keyboard"), // not in the sidebar: from "Mouse & keyboard"
    ('\u{E99A}', "Agents"),
    ('\u{E7C4}', "Multitasking"),
    ('\u{EE3F}', "Lock screen"),
    ('\u{E91B}', "Desktop"),
    ('\u{E765}', "Typing & clipboard"),
    ('\u{E943}', "For developers"),
    ('\u{E722}', "Cameras & USB"),
    ('\u{E721}', "Search index"),
    ('\u{EC7A}', "Windows tools"),
    ('\u{E81C}', "Older programs"),
    ('\u{E756}', "Terminal"),
    ('\u{E945}', "Power plan maker"), // not in the sidebar: from "Power"
    ('\u{E7F4}', "USB screens"),
];

const SEC_SYSTEM: usize = 0;
const SEC_DISPLAY: usize = 1;
const SEC_NIGHT: usize = 2;
const SEC_APPS: usize = 3;
const SEC_STARTUP: usize = 4;
const SEC_DEFAULTS: usize = 5;
const SEC_SOUND: usize = 6;
const SEC_SOUNDS: usize = 7;
const SEC_NOTES: usize = 8;
const SEC_INPUT: usize = 9;
const SEC_POINTERS: usize = 10;
const SEC_BLUETOOTH: usize = 11;
const SEC_PRINTERS: usize = 12;
const SEC_WIFI: usize = 13;
const SEC_NETWORK: usize = 14;
const SEC_VPN: usize = 15;
const SEC_POWER: usize = 16;
const SEC_STORAGE: usize = 17;
const SEC_PERSONAL: usize = 18;
const SEC_THEMES: usize = 19;
const SEC_SAVER: usize = 20;
const SEC_LIGHTING: usize = 21;
const SEC_GLASS: usize = 22;
const SEC_FONTS: usize = 23;
const SEC_ACCESS: usize = 24;
const SEC_ACCOUNT: usize = 25;
const SEC_TIME: usize = 26;
const SEC_REGION: usize = 27;
const SEC_PRIVACY: usize = 28;
const SEC_UPDATE: usize = 29;
const SEC_BACKGROUND: usize = 30;
const SEC_DOCK: usize = 31;
const SEC_ABOUT: usize = 32;
const SEC_COMPUTER: usize = 33;
const SEC_BACKUP: usize = 34;
const SEC_RECOVERY: usize = 35;
const SEC_TROUBLE: usize = 36;
const SEC_RATING: usize = 37;
const SEC_GAMEPADS: usize = 38;
const SEC_AUTOPLAY: usize = 39;
const SEC_SHARING: usize = 40;
const SEC_REMOTE: usize = 41;
const SEC_FEATURES: usize = 42;
const SEC_GAMING: usize = 43;
const SEC_USERS: usize = 44;
const SEC_PASSWORDS: usize = 45;
const SEC_DEFENDER: usize = 46;
const SEC_FIREWALL: usize = 47;
const SEC_PERMISSIONS: usize = 48;
const SEC_ENCRYPTION: usize = 49;
const SEC_SPEECH: usize = 50;
const SEC_FANS: usize = 51;
const SEC_KEYBOARD: usize = 52;
const SEC_AGENTS: usize = 53;
const SEC_MULTITASK: usize = 54;
const SEC_LOCK: usize = 55;
const SEC_DESKTOP: usize = 56;
const SEC_TYPING: usize = 57;
const SEC_DEVELOPER: usize = 58;
const SEC_CAMERAS: usize = 59;
const SEC_INDEX: usize = 60;
const SEC_TOOLS: usize = 61;
const SEC_OLD: usize = 62;
const SEC_TERMINAL: usize = 63;
const SEC_PLANS: usize = 64;
const SEC_USBSCREEN: usize = 65;
const TIMER_DISARM: usize = 1;
/// For a page that changes by itself while it is looked at ([`page::Page::tick`]): a countdown,
/// a microphone's level. Set by the page, killed as soon as no page needs it.
const TIMER_PAGE: usize = 2;
/// One-shot: what was found is not marked any longer, or not waited for.
const TIMER_FOUND: usize = 3;
/// How long what was found is marked, and how long a page may take to show it.
const MARKED_MS: u32 = 2200;
const AWAITED_MS: u32 = 8000;
const SOUGHT_ABOVE: f32 = 70.0;
/// Content starts below the page title.
const PAGE_Y: f32 = 92.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Nav(usize),
    System(system::Hit),
    Table(table::Hit),
    Personal(personal_page::Hit),
    /// The search box, its clear button, and one of what was found.
    Find,
    FindClear,
    Found(usize),
    /// Something on a [`page::Page`].
    Page(usize),
}

/// What the keyboard is at, once Tab was pressed.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    /// A section in the list.
    Section(usize),
    /// Something on the page, and where it is when the page is not scrolled.
    On(Hit, Rect),
}

struct Styles {
    nav: TextStyle,
    glyph: TextStyle,
    clear: TextStyle,
    title: TextStyle,
    row_title: TextStyle,
    row_sub: TextStyle,
    body: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Model {
    renderer: Renderer,
    st: Styles,
    section: usize,
    hover: Option<Hit>,
    note: Option<(String, bool)>,
    opaque: bool,
    system: Option<system::SystemPage>,
    apps: Option<apps_page::AppsPage>,
    query: String,
    copied: bool,
    /// Those of the apps.
    icons: icons::Icons,
    personal: Option<personal_page::PersonalPage>,
    /// The open section, when it is one of the simpler pages.
    page: Option<(usize, Box<dyn page::Page>)>,
    /// Pages left while they were in the middle of something.
    kept: Vec<(usize, Box<dyn page::Page>)>,
    /// What is searched for; typing goes there while `finding`.
    find: String,
    finding: bool,
    found: Vec<search::Found>,
    /// The one Enter opens.
    found_at: usize,
    /// How far the list of sections is scrolled.
    nav_scroll: f32,
    /// The thing on the page that was found: it is scrolled to and marked for a moment.
    sought: Option<search::Found>,
    /// What Enter would click; `None` while the mouse is used.
    spot: Option<Spot>,
    /// The window, once it exists (pages with workers post to it).
    win: Option<Win>,
    /// Vertical scroll of the page.
    scroll: f32,
    closing: doing::Closing,
}

/// Whether a page that was left has to stay: it is in the middle of something.
fn still((of, p): &(usize, Box<dyn page::Page>)) -> bool {
    p.busy() || doing::on(*of)
}

impl Model {
    /// No page is open yet ([`Model::open_section`]).
    fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            nav: r.text_style(FONT, 13.0, N, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 15.0, N, Align::Center)?,
            clear: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            title: r.text_style(FONT_DISPLAY, 26.0, S, Align::Leading)?,
            row_title: r.text_style(FONT, 13.5, S, Align::Leading)?,
            row_sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
            body: r.text_style(FONT, 12.5, N, Align::Leading)?,
        };
        Ok(Self {
            renderer: r,
            st,
            section: 0,
            hover: None,
            note: None,
            opaque: false,
            system: None,
            apps: None,
            query: String::new(),
            copied: false,
            icons: icons::Icons::new(20),
            personal: None,
            page: None,
            kept: Vec::new(),
            find: String::new(),
            finding: false,
            found: Vec::new(),
            found_at: 0,
            nav_scroll: 0.0,
            sought: None,
            spot: None,
            win: None,
            scroll: 0.0,
            closing: doing::Closing::new(WORD),
        })
    }

    /// Shows a section, reading its data the first time.
    fn open_section(&mut self, i: usize) {
        let left = std::mem::replace(&mut self.section, i);
        if left != i {
            match left {
                SEC_APPS => self.icons.clear(),
                SEC_PERSONAL => self.personal.iter_mut().for_each(|p| p.left()),
                _ => {}
            }
        }
        self.spot = None;
        self.sought = None;
        self.show_in_list(i);
        self.note = None;
        self.copied = false;
        self.scroll = 0.0;
        doing::at(i);
        if i == SEC_PERSONAL {
            match &mut self.personal {
                Some(p) => p.refresh(),
                None => self.personal = personal_page::PersonalPage::new(&self.renderer).ok(),
            }
        }
        if let Some((_, p)) = self.page.as_mut().filter(|(of, _)| *of == i) {
            p.refresh();
        } else {
            if let Some(left) = &self.page
                && still(left)
            {
                self.kept.extend(self.page.take());
            }
            let kept = self.kept.iter().position(|(of, _)| *of == i);
            self.page = match kept {
                Some(k) => Some(self.kept.remove(k)),
                None => self.make_page(i).map(|p| (i, p)),
            };
            if let (Some((_, p)), Some(win)) = (&mut self.page, self.win) {
                p.window(win);
            }
        }
        if i == SEC_SYSTEM && self.system.is_none() {
            self.system = system::SystemPage::new(&self.renderer, self.win).ok();
        }
        if i == SEC_APPS && self.apps.is_none() {
            match apps_page::AppsPage::open(&self.renderer, self.win) {
                Ok(mut a) => {
                    a.table.set_query(&self.query);
                    self.apps = Some(a);
                }
                Err(e) => self.note = Some((format!("Can't show apps: {e}"), true)),
            }
        }
    }

    /// Scrolls the list of sections so that the line of section `i` is in view.
    fn show_in_list(&mut self, i: usize) {
        if let Some(win) = self.win
            && self.find.is_empty()
        {
            let at = NAV.iter().position(|&s| s == nav::shown(i)).unwrap_or(0);
            let top = at as f32 * NAV_ROW;
            let room = App::size(win).1 - NAV_Y;
            if room > NAV_ROW {
                let least = (top + NAV_ROW + 8.0 - room).max(0.0);
                self.nav_scroll = self.nav_scroll.clamp(least.min(top), top);
            }
        }
    }

    // --- the keyboard ---

    /// What Tab goes through on the page, where it is when the page is not scrolled.
    fn stops(&self, size: (f32, f32)) -> Vec<(Hit, Rect)> {
        let area = self.page_area(size);
        if let Some((_, p)) = &self.page {
            let on = p.stops(area).into_iter();
            return on.map(|(h, r)| (Hit::Page(h), r)).collect();
        }
        let all = Rect::new(area.x, area.y, area.w, self.content_height(size));
        match self.section {
            SEC_SYSTEM => self.system.as_ref().map(|p| {
                let of = |x, y| p.hit(area, x, y).map(Hit::System);
                stops::find(all, of)
            }),
            SEC_PERSONAL => self.personal.as_ref().map(|p| {
                let of = |x, y| p.hit(area, x, y).map(Hit::Personal);
                stops::find(all, of)
            }),
            SEC_APPS => self.apps.as_ref().map(|a| {
                let pane = self.apps_pane();
                let of = |x, y| {
                    let hit = a.table.hit(area, pane.as_ref(), x, y);
                    // The arrows go through the rows.
                    hit.filter(|h| !matches!(h, table::Hit::Row(_)))
                        .map(Hit::Table)
                };
                stops::find(area, of)
            }),
            _ => None,
        }
        .unwrap_or_default()
    }

    /// The text box of the page that is typed in.
    fn typing(&self) -> Option<usize> {
        self.page.as_ref().and_then(|(_, p)| p.typing())
    }

    fn is_field(&self, hit: Hit) -> bool {
        match (hit, &self.page) {
            (Hit::Page(h), Some((_, p))) => p.is_field(h),
            _ => false,
        }
    }

    /// Goes on to something on the page: a text box is typed in at once.
    fn go_to(&mut self, (hit, at): (Hit, Rect), win: Win) {
        let size = App::size(win);
        if self.is_field(hit) {
            page::clicked(|| self.apply(win, hit));
        }
        self.finding = false;
        self.spot = Some(Spot::On(hit, at));
        let view = self.page_area(size);
        self.scroll = stops::scrolled(self.scroll, at.offset(0.0, -self.scroll), view);
        self.scroll_by(0.0, size);
    }

    /// Tab, or Shift+Tab: the search box, the list of sections, the page, and around again.
    fn tab(&mut self, back: bool, win: Win) {
        let stops = self.stops(App::size(win));
        let now = match self.spot {
            _ if self.finding => None,
            Some(Spot::On(hit, at)) => Some((hit, at)),
            Some(Spot::Section(_)) => None,
            // Where one types.
            None => self.typing().and_then(|f| {
                let there = stops.iter().find(|s| s.0 == Hit::Page(f));
                there.copied()
            }),
        };
        let in_list = matches!(self.spot, Some(Spot::Section(_)));
        let list = (self.find.is_empty()).then(|| Spot::Section(nav::shown(self.section)));
        let to = match (self.finding, in_list, back) {
            // From the search box: the list, then the page; back, the page's end.
            (true, _, false) if list.is_some() => None,
            (true, ..) => stops::next(&stops, None, back),
            (_, true, false) => stops::next(&stops, None, false),
            (_, true, true) => None,
            _ => stops::next(&stops, now, back),
        };
        if let Some(to) = to {
            return self.go_to(to, win);
        }
        let find = match (self.finding, in_list) {
            (true, _) => false,
            (_, true) => true,
            _ => !back || list.is_none(),
        };
        self.finding = find;
        self.spot = if find { None } else { list };
        if let Some(Spot::Section(s)) = self.spot {
            self.show_in_list(s);
        }
    }

    /// Enter or Space on what the keyboard is at; whether there is something.
    fn press_spot(&mut self, win: Win) -> bool {
        match self.spot {
            Some(Spot::Section(s)) => {
                self.open_section(s);
                self.spot = Some(Spot::Section(s));
                true
            }
            Some(Spot::On(hit, at)) if !self.is_field(hit) => {
                page::clicked(|| self.apply(win, hit));
                // Unless that led elsewhere.
                if self.spot.is_some() {
                    self.spot = Some(Spot::On(hit, at));
                    self.find_spot(App::size(win));
                }
                true
            }
            _ => false,
        }
    }

    /// Where what the keyboard is at is now: the page may have changed.
    fn find_spot(&mut self, size: (f32, f32)) {
        if let Some(Spot::On(hit, _)) = self.spot
            && let Some(s) = self.stops(size).into_iter().find(|s| s.0 == hit)
        {
            self.spot = Some(Spot::On(s.0, s.1));
        }
    }

    /// The arrow keys and the like; whether the key was used.
    fn arrow(&mut self, k: u16, win: Win) -> bool {
        let size = App::size(win);
        let (up, down) = (k == VK_UP.0, k == VK_DOWN.0);
        let (left, right) = (k == VK_LEFT.0, k == VK_RIGHT.0);
        match self.spot {
            Some(Spot::Section(s)) => {
                let at = NAV.iter().position(|&n| n == s).unwrap_or(0);
                let to = match k {
                    _ if up => at.saturating_sub(1),
                    _ if down => at + 1,
                    _ if k == VK_HOME.0 => 0,
                    _ if k == VK_END.0 => NAV.len(),
                    _ if right => {
                        self.tab(false, win);
                        return true;
                    }
                    _ => return false,
                };
                let s = NAV[to.min(NAV.len() - 1)];
                self.spot = Some(Spot::Section(s));
                self.show_in_list(s);
                return true;
            }
            Some(Spot::On(hit, at)) if left || right => {
                let area = self.page_area(size);
                let by = if left { -0.05 } else { 0.05 };
                if let (Hit::Page(h), Some((_, p))) = (hit, &mut self.page)
                    && let Some(note) = p.nudge(h, by, area)
                {
                    self.note = note.or(self.note.take());
                    return true;
                }
                // Along a row of buttons.
                if let Some(to) = stops::next(&self.stops(size), Some((hit, at)), left)
                    && to.1.y < at.bottom()
                    && at.y < to.1.bottom()
                {
                    self.go_to(to, win);
                }
                return true;
            }
            _ => {}
        }
        let area = self.page_area(size);
        if let Some((_, p)) = &mut self.page
            && p.key(k, area)
        {
            return true;
        }
        if self.section == SEC_APPS {
            return false; // the rows of the table
        }
        if let Some(Spot::On(hit, at)) = self.spot
            && (up || down)
            && let Some(to) = stops::toward(&self.stops(size), (hit, at), up)
        {
            self.go_to(to, win);
            return true;
        }
        let screen = (area.h / 64.0 - 1.0).max(1.0);
        let notches = match k {
            _ if up => 1.0,
            _ if down => -1.0,
            _ if k == VK_PRIOR.0 => screen,
            _ if k == VK_NEXT.0 => -screen,
            // In a text box they mean something else.
            _ if self.typing().is_some() => return false,
            _ if k == VK_HOME.0 => f32::MAX / 100.0,
            _ if k == VK_END.0 => f32::MIN / 100.0,
            _ => return false,
        };
        self.scroll_by(notches, size);
        true
    }

    /// A worker of a page's has something, or a "Click again" ended.
    fn woke(&mut self) {
        let mut note = None;
        let mut from = self.section;
        for (of, p) in self.page.iter_mut().chain(&mut self.kept) {
            doing::at(*of);
            if let Some(n) = p.woke() {
                (note, from) = (Some(n), *of);
            }
        }
        doing::at(self.section);
        self.kept.retain(still);
        if let Some(p) = &mut self.system {
            p.woke();
        }
        if let Some(a) = &mut self.apps
            && let Some(n) = a.woke()
        {
            (note, from) = (Some(n), SEC_APPS);
        }
        // Nobody sees it any more: the next window says what went wrong.
        if self.closing.hidden()
            && let Some((text, true)) = &note
        {
            self.closing.wrong(&format!("{}: {text}", SECTIONS[from].1));
        }
        self.note = note.or(self.note.take());
        // Windows' names of things may have come.
        if !self.find.is_empty() {
            self.found = search::find(&self.find);
            self.found_at = self.found_at.min(self.found.len().saturating_sub(1));
        }
    }

    /// Lets pages go on with what moves by itself; whether one still does.
    fn tick(&mut self) -> bool {
        let mut on = false;
        for (of, p) in self.page.iter_mut().chain(&mut self.kept) {
            doing::at(*of);
            let note = p.tick();
            self.note = note.or(self.note.take());
            on |= p.ticking();
        }
        doing::at(self.section);
        self.kept.retain(still);
        on
    }

    fn make_page(&self, section: usize) -> Option<Box<dyn page::Page>> {
        fn list<S: page::Source + 'static>(r: &Renderer, s: S) -> Option<Box<dyn page::Page>> {
            Some(Box::new(page::ListPage::new(r, s).ok()?))
        }
        fn tiled<S: tiles::Tiled + 'static>(r: &Renderer, s: S) -> Option<Box<dyn page::Page>> {
            Some(Box::new(tiles::TiledPage::new(r, s).ok()?))
        }
        let (r, win) = (&self.renderer, self.win);
        match section {
            SEC_NIGHT => list(r, lists::Night),
            SEC_STARTUP => list(r, startup_page::StartupPage::new(win)),
            SEC_DEFAULTS => list(r, defaults_page::DefaultsPage::new(win)),
            SEC_DISPLAY => Some(Box::new(display_page::DisplayPage::new(r, win).ok()?)),
            SEC_SOUND => Some(Box::new(sound_page::SoundPage::new(r, win).ok()?)),
            SEC_SOUNDS => list(r, sounds_page::SoundsPage::new(win)),
            SEC_INPUT => Some(Box::new(peripherals_page::MousePage::new(r, win).ok()?)),
            SEC_NOTES => list(r, notes_page::NotesPage::new(win)),
            SEC_BLUETOOTH => list(r, bluetooth_page::BluetoothPage::new(win)),
            SEC_PRINTERS => Some(Box::new(printers_page::DevicesPage::new(r, win).ok()?)),
            SEC_WIFI => list(r, wifi_page::WifiPage::new(win)),
            SEC_NETWORK => list(r, network_page::NetworkPage::new(win)),
            SEC_VPN => list(r, vpn_page::VpnPage::new(win)),
            SEC_POWER => list(r, power_page::PowerPage::new(win)),
            SEC_POINTERS => tiled(r, pointers_page::PointersPage::new(r, win)),
            SEC_THEMES => tiled(r, themes_page::ThemesPage::new(win)),
            SEC_SAVER => tiled(r, saver_page::SaverPage::new(win)),
            SEC_STORAGE => Some(Box::new(storage_page::StoragePage::new(r, win).ok()?)),
            SEC_GLASS => Some(Box::new(glass_page::GlassPage::new(r).ok()?)),
            SEC_LIGHTING => Some(Box::new(lighting_page::LightingPage::new(r).ok()?)),
            SEC_FONTS => Some(Box::new(fonts_page::FontsPage::new(r, win).ok()?)),
            SEC_ACCOUNT => list(r, account_page::AccountPage::new(win)),
            SEC_ACCESS => list(r, access_page::AccessPage::new(win)),
            SEC_TIME => list(r, time_page::TimePage::new(win)),
            SEC_REGION => list(r, region_page::RegionPage::new(win)),
            SEC_PRIVACY => list(r, privacy_page::PrivacyPage::new(win)),
            SEC_UPDATE => list(r, update_page::UpdatePage::new(win)),
            SEC_BACKGROUND => list(r, background_page::BackgroundPage::new(win)),
            SEC_DOCK => list(r, dock_page::DockPage::new()),
            SEC_ABOUT => list(r, about_page::AboutPage::new(win)),
            SEC_COMPUTER => list(r, computer_page::ComputerPage::new(win)),
            SEC_BACKUP => list(r, backup_page::BackupPage::new(win)),
            SEC_RECOVERY => list(r, recovery_page::RecoveryPage::new(win)),
            SEC_TROUBLE => list(r, trouble_page::TroublePage::new(win)),
            SEC_RATING => list(r, rating_page::RatingPage::new(win)),
            SEC_GAMEPADS => Some(Box::new(gamepads_page::GamepadsPage::new(r).ok()?)),
            SEC_AUTOPLAY => list(r, autoplay_page::AutoplayPage::new(win)),
            SEC_SHARING => list(r, sharing_page::SharingPage::new(win)),
            SEC_REMOTE => list(r, remote_page::RemotePage::new(win)),
            SEC_FEATURES => list(r, features_page::FeaturesPage::new(win)),
            SEC_GAMING => list(r, gaming_page::GamingPage::new(win)),
            SEC_USERS => list(r, users_page::UsersPage::new(win)),
            SEC_PASSWORDS => list(r, passwords_page::PasswordsPage::new(win)),
            SEC_DEFENDER => list(r, defender_page::DefenderPage::new(win)),
            SEC_FIREWALL => Some(Box::new(firewall_page::FirewallPage::new(r, win).ok()?)),
            SEC_PERMISSIONS => list(r, permissions_page::PermissionsPage::new(win)),
            SEC_ENCRYPTION => list(r, encryption_page::EncryptionPage::new(win)),
            SEC_SPEECH => list(r, speech_page::SpeechPage::new(win)),
            SEC_FANS => Some(Box::new(fans_page::FansPage::new(r, win).ok()?)),
            SEC_KEYBOARD => Some(Box::new(
                keyboard_page::KeyboardPage::new(r, win, None).ok()?,
            )),
            SEC_AGENTS => list(r, agents_page::AgentsPage::new(win)),
            SEC_MULTITASK => Some(Box::new(multitask_page::MultitaskPage::new(r).ok()?)),
            SEC_LOCK => list(r, lock_page::LockPage::new(win)),
            SEC_DESKTOP => list(r, desktop_page::DesktopPage::new(win)),
            SEC_TYPING => list(r, typing_page::TypingPage::new()),
            SEC_DEVELOPER => list(r, developer_page::DeveloperPage::new(win)),
            SEC_CAMERAS => list(r, cameras_page::CamerasPage::new(win)),
            SEC_INDEX => list(r, index_page::IndexPage::new(win)),
            SEC_TOOLS => list(r, tools_page::ToolsPage::new(win)),
            SEC_OLD => list(r, compat_page::CompatPage::new(win)),
            SEC_TERMINAL => list(r, terminal_page::TerminalPage::new(r, win)),
            SEC_PLANS => Some(Box::new(plans_page::PlansPage::new(r, win).ok()?)),
            SEC_USBSCREEN => Some(Box::new(usbscreen_page::UsbScreenPage::new(r, win).ok()?)),
            _ => None,
        }
    }

    /// The area under the page title.
    fn page_area(&self, size: (f32, f32)) -> Rect {
        let x = self.content_x();
        Rect::new(
            x,
            PAGE_Y,
            (size.0 - x - PAD).max(0.0),
            (size.1 - PAGE_Y - 44.0).max(0.0),
        )
    }

    /// Height of the current page's content, for scrolling (0: the page does not scroll).
    fn content_height(&self, size: (f32, f32)) -> f32 {
        let area = self.page_area(size);
        if let Some((_, p)) = &self.page {
            return p.height(area);
        }
        match self.section {
            SEC_SYSTEM => self.system.as_ref().map_or(0.0, |p| p.content_height(area)),
            SEC_PERSONAL => self
                .personal
                .as_ref()
                .map_or(0.0, |p| p.content_height(area)),
            _ => 0.0,
        }
    }

    fn find_rect() -> Rect {
        Rect::new(10.0, 48.0, SIDEBAR_W - 20.0, 34.0)
    }

    fn find_clear_rect() -> Rect {
        let r = Self::find_rect();
        Rect::new(r.right() - 32.0, r.y + 3.0, 28.0, r.h - 6.0)
    }

    /// What was found, in place of the sections while something is searched for.
    fn found_rows(&self) -> Vec<Rect> {
        (0..self.found.len())
            .map(|i| {
                let y = NAV_Y + i as f32 * FOUND_ROW - self.nav_scroll;
                Rect::new(10.0, y, SIDEBAR_W - 20.0, FOUND_ROW - 4.0)
            })
            .collect()
    }

    fn set_find(&mut self, text: String) {
        if !text.is_empty() {
            windows_names::load(self.win);
        }
        self.found = search::find(&text);
        self.find = text;
        self.found_at = 0;
        self.nav_scroll = 0.0;
    }

    /// Opens what was found and goes back to the list of sections.
    fn open_found(&mut self, i: usize) {
        if let Some(f) = self.found.get(i).copied() {
            self.set_find(String::new());
            self.finding = false;
            self.open_section(f.section);
            // Nothing is called as its page.
            if f.title != SECTIONS[f.section].1 {
                self.sought = Some(f);
            }
            if let Some(win) = self.win {
                let there = self.seek(App::size(win));
                if self.sought.is_some() {
                    win.set_timer(TIMER_FOUND, if there { MARKED_MS } else { AWAITED_MS });
                }
            }
        }
    }

    /// Where what was found is on the page, which is laid out at `area`.
    fn sought_at(&self, area: Rect) -> Option<Rect> {
        let f = self.sought?;
        let (_, p) = self.page.as_ref().filter(|(of, _)| *of == f.section)?;
        f.names().find_map(|n| p.place(area, n))
    }

    /// Scrolls to what was found; whether the page has it (by now).
    fn seek(&mut self, size: (f32, f32)) -> bool {
        let area = self.page_area(size);
        let Some(at) = self.sought_at(area) else {
            return false;
        };
        // With a little of what is above it, so that one sees that there is more.
        self.scroll = at.y - area.y - SOUGHT_ABOVE;
        self.scroll_by(0.0, size);
        true
    }

    /// A key for the search box; returns whether it used it.
    fn find_key(&mut self, k: u16, size: (f32, f32)) -> bool {
        let last = self.found.len().saturating_sub(1);
        match k {
            _ if k == VK_DOWN.0 => self.found_at = (self.found_at + 1).min(last),
            _ if k == VK_UP.0 => self.found_at = self.found_at.saturating_sub(1),
            _ if k == VK_RETURN.0 => {
                self.open_found(self.found_at);
                return true;
            }
            _ if k == VK_ESCAPE.0 => {
                self.finding = !self.find.is_empty();
                self.set_find(String::new());
                return true;
            }
            _ => return false,
        }
        // Keep the one picked in view.
        let (top, room) = (self.found_at as f32 * FOUND_ROW, size.1 - NAV_Y);
        self.nav_scroll = self
            .nav_scroll
            .clamp((top + FOUND_ROW - room).max(0.0).min(top), top);
        true
    }

    fn find_char(&mut self, c: char) {
        let mut t = self.find.clone();
        match c {
            '\u{8}' => {
                t.pop();
            }
            '\u{7f}' => t.clear(), // Ctrl+Backspace
            c if !c.is_control() => t.push(c),
            _ => return,
        }
        self.set_find(t);
    }

    /// Scrolls the list of sections, where it is longer than the window.
    fn scroll_nav(&mut self, notches: f32, size: (f32, f32)) {
        let list = if self.find.is_empty() {
            NAV.len() as f32 * NAV_ROW
        } else {
            self.found.len() as f32 * FOUND_ROW
        };
        let max = (NAV_Y + list + 8.0 - size.1).max(0.0);
        self.nav_scroll = (self.nav_scroll - crow_win32::wheel::by(notches, 64.0, size.1 - NAV_Y))
            .clamp(0.0, max);
    }

    fn scroll_by(&mut self, notches: f32, size: (f32, f32)) {
        let page = self.page_area(size).h;
        let max = (self.content_height(size) - page).max(0.0);
        self.scroll = (self.scroll - crow_win32::wheel::by(notches, 64.0, page)).clamp(0.0, max);
    }

    /// The page area moved up by the scroll: where scrolled content is laid out.
    fn scrolled_area(&self, size: (f32, f32)) -> Rect {
        let a = self.page_area(size);
        Rect::new(a.x, a.y - self.scroll, a.w, a.h)
    }

    fn apps_pane(&self) -> Option<table::Pane> {
        self.apps.as_ref().and_then(|a| a.pane())
    }

    /// Loads icons for the app rows about to be drawn.
    fn ensure_icons(&mut self, size: (f32, f32), d: u32) {
        let area = self.page_area(size);
        let px = dpi::to_px(20.0, d).max(16) as u32;
        let paths: Vec<String> = match (self.section, &self.apps) {
            (SEC_APPS, Some(a)) => a
                .table
                .visible(area)
                .filter_map(|r| r.icon.clone())
                .collect(),
            _ => return,
        };
        self.icons.resize(px);
        for p in paths {
            self.icons.want(&self.renderer, &p);
        }
    }

    fn content_x(&self) -> f32 {
        SIDEBAR_W + PAD
    }

    /// The sections' rows in the sidebar.
    fn nav_rows(&self) -> Vec<(usize, Rect)> {
        NAV.iter()
            .enumerate()
            .map(|(i, &s)| {
                let y = NAV_Y + i as f32 * NAV_ROW - self.nav_scroll;
                (s, Rect::new(10.0, y, SIDEBAR_W - 20.0, NAV_ROW - 4.0))
            })
            .collect()
    }

    fn hit(&self, size: (f32, f32), x: f32, y: f32) -> Option<Hit> {
        if !self.find.is_empty() && Self::find_clear_rect().contains(x, y) {
            return Some(Hit::FindClear);
        }
        if Self::find_rect().contains(x, y) {
            return Some(Hit::Find);
        }
        if x < SIDEBAR_W && !self.find.is_empty() {
            return self
                .found_rows()
                .iter()
                .position(|r| y >= NAV_Y && r.contains(x, y))
                .map(Hit::Found);
        }
        if x < SIDEBAR_W && y >= NAV_Y {
            return self
                .nav_rows()
                .iter()
                .find(|(_, r)| r.contains(x, y))
                .map(|(s, _)| Hit::Nav(*s));
        }
        if let Some((_, p)) = &self.page {
            if !self.page_area(size).contains(x, y) {
                return None;
            }
            return p.hit(self.scrolled_area(size), x, y).map(Hit::Page);
        }
        match self.section {
            _ if !self.page_area(size).contains(x, y)
                && matches!(self.section, SEC_SYSTEM | SEC_PERSONAL) =>
            {
                None
            }
            SEC_SYSTEM => self
                .system
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::System),
            SEC_PERSONAL => self
                .personal
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Personal),
            SEC_APPS => self.apps.as_ref().and_then(|a| {
                a.table
                    .hit(self.page_area(size), self.apps_pane().as_ref(), x, y)
                    .map(Hit::Table)
            }),
            _ => None,
        }
    }

    /// Applies a click.
    fn apply(&mut self, win: Win, hit: Hit) -> bool {
        self.finding = matches!(hit, Hit::Find | Hit::FindClear);
        match hit {
            Hit::Find => true,
            Hit::FindClear => {
                self.set_find(String::new());
                true
            }
            Hit::Found(i) => {
                self.open_found(i);
                true
            }
            Hit::Page(h) => {
                if let Some((_, p)) = &mut self.page {
                    self.note = p.click(h, win);
                    if p.turned() {
                        self.scroll = 0.0;
                    }
                }
                let size = App::size(win);
                self.scroll_by(0.0, size);
                true
            }
            Hit::Nav(i) => {
                self.open_section(i);
                true
            }
            Hit::System(system::Hit::CopySpecs) => {
                if let Some(p) = &self.system {
                    match crow_win32::clipboard::set_text(win, &p.specs_text()) {
                        Ok(()) => self.copied = true,
                        Err(e) => self.note = Some((format!("Can't copy: {}", e.message()), true)),
                    }
                }
                true
            }
            Hit::Personal(personal_page::Hit::Link(i)) => {
                self.note = personal_page::LINKS[i].1.run(win);
                true
            }
            Hit::Personal(h) => {
                if let Some(p) = &mut self.personal {
                    self.note = p.apply(h, win);
                }
                self.scroll_by(0.0, App::size(win));
                true
            }
            Hit::Table(table::Hit::Action(i)) => {
                use apps_page::Action;
                let act = self.apps.as_mut().and_then(|a| a.action(i));
                let open = |what: &str, target: &str| {
                    crow_win32::shell::open(target)
                        .err()
                        .map(|e| (format!("Can't open {what}: {}", e.message()), true))
                };
                self.note = match act {
                    Some(Action::Armed) => {
                        win.kill_timer(TIMER_DISARM);
                        win.set_timer(TIMER_DISARM, 4000);
                        None
                    }
                    Some(Action::OpenLocation(l)) => open("the folder", &l),
                    Some(Action::Features) => {
                        go(win, SEC_FEATURES);
                        None
                    }
                    Some(Action::Did(note)) => note,
                    None => None,
                };
                true
            }
            Hit::Table(h) => {
                if let Some(a) = &mut self.apps {
                    a.table.click(h);
                }
                self.note = None;
                true
            }
        }
    }

    fn draw_find(&self, c: &mut Canvas<'_>) {
        let r = Self::find_rect();
        let lit = self.finding || self.hover == Some(Hit::Find);
        c.fill_round_rect(r, 8.0, if lit { CARD_HOVER } else { CARD });
        if self.finding {
            c.stroke_round_rect(r.inset(0.5, 0.5), 7.5, ACCENT, 1.0);
        }
        let glyph = Rect::new(r.x + 8.0, r.y, 20.0, r.h);
        c.text(&[0xE721], &self.st.glyph, glyph, MUTED);
        let room = Rect::new(r.x + 34.0, r.y, r.w - 68.0, r.h);
        if self.find.is_empty() {
            // Not under the caret.
            let x = if self.finding { 5.0 } else { 0.0 };
            c.text(
                &utf16("Find a setting"),
                &self.st.nav,
                room.offset(x, 0.0),
                MUTED,
            );
        } else {
            c.text(&utf16(&self.find), &self.st.nav, room, TEXT);
            let x = Self::find_clear_rect();
            if self.hover == Some(Hit::FindClear) {
                c.fill_round_rect(x, 6.0, CARD_HOVER);
            }
            c.text(&[0xE711], &self.st.clear, x, MUTED);
        }
        if self.finding {
            let w = self.renderer.measure(&utf16(&self.find), &self.st.nav);
            let x = room.x + w.min(room.w) + 1.0;
            c.fill_rect(Rect::new(x, r.y + 9.0, 1.0, r.h - 18.0), TEXT);
        }
    }

    fn draw_found(&self, c: &mut Canvas<'_>) {
        if self.found.is_empty() {
            let r = Rect::new(22.0, NAV_Y + 4.0, SIDEBAR_W - 44.0, 24.0);
            c.text(&utf16("Nothing found"), &self.st.nav, r, MUTED);
        }
        for (i, (f, r)) in self.found.iter().zip(self.found_rows()).enumerate() {
            if i == self.found_at {
                c.fill_round_rect(r, 8.0, CARD_HOVER);
            } else if self.hover == Some(Hit::Found(i)) {
                c.fill_round_rect(r, 8.0, CARD);
            }
            let (glyph, section) = SECTIONS[f.section];
            let at = Rect::new(r.x + 8.0, r.y, 24.0, r.h);
            c.text(&utf16(&glyph.to_string()), &self.st.glyph, at, TEXT);
            let line = |y: f32, h: f32| Rect::new(r.x + 40.0, r.y + y, r.w - 44.0, h);
            if f.title == section {
                c.text(&utf16(f.title), &self.st.nav, line(0.0, r.h), TEXT);
            } else {
                c.text(&utf16(f.title), &self.st.nav, line(3.0, 20.0), TEXT);
                c.text(&utf16(section), &self.st.row_sub, line(22.0, 16.0), MUTED);
            }
        }
    }

    fn draw(&self, c: &mut Canvas<'_>) {
        let size = c.size();
        let (w, h) = size;
        c.clear(Color::TRANSPARENT);
        c.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            if self.opaque {
                BASE_OPAQUE
            } else {
                crow_theme::window::base()
            },
        );
        c.fill_rect(Rect::new(0.0, 0.0, SIDEBAR_W, h), SIDEBAR_TINT);
        crow_ui::glass::sheen(c);

        // Sidebar.
        c.text(
            &utf16("Settings"),
            &self.st.row_title,
            Rect::new(22.0, 12.0, 180.0, 32.0),
            TEXT,
        );
        self.draw_find(c);
        let list = Rect::new(0.0, NAV_Y - 4.0, SIDEBAR_W, h - NAV_Y + 4.0);
        c.clip(list, |c| {
            if !self.find.is_empty() {
                return self.draw_found(c);
            }
            for (i, r) in self.nav_rows() {
                let active = i == nav::shown(self.section);
                if active {
                    c.fill_round_rect(r, 8.0, CARD_HOVER);
                    c.fill_round_rect(Rect::new(r.x, r.y + 10.0, 3.0, r.h - 20.0), 1.5, ACCENT);
                } else if self.hover == Some(Hit::Nav(i)) {
                    c.fill_round_rect(r, 8.0, CARD);
                }
                if self.spot == Some(Spot::Section(i)) {
                    stops::draw(c, r);
                }
                let (glyph, label) = SECTIONS[i];
                c.text(
                    &utf16(&glyph.to_string()),
                    &self.st.glyph,
                    Rect::new(r.x + 8.0, r.y, 24.0, r.h),
                    TEXT,
                );
                c.text(
                    &utf16(label),
                    &self.st.nav,
                    Rect::new(r.x + 40.0, r.y, r.w - 44.0, r.h),
                    TEXT,
                );
            }
        });

        // Title.
        let x = self.content_x();
        c.text(
            &utf16(SECTIONS[self.section].1),
            &self.st.title,
            Rect::new(x, 30.0, w - x - PAD, 44.0),
            TEXT,
        );

        match self.section {
            _ if self.page.is_some() => {
                if let Some((_, p)) = &self.page {
                    let hover = match self.hover {
                        Some(Hit::Page(h)) => Some(h),
                        _ => None,
                    };
                    let (area, view) = (self.scrolled_area(size), self.page_area(size));
                    c.clip(view, |c| p.draw(c, &self.renderer, area, view, hover));
                }
            }
            SEC_SYSTEM => {
                if let Some(p) = &self.system {
                    let hover = match self.hover {
                        Some(Hit::System(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| {
                        p.draw(c, area, hover, self.copied)
                    });
                }
            }
            SEC_PERSONAL => {
                if let Some(p) = &self.personal {
                    let hover = match self.hover {
                        Some(Hit::Personal(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| {
                        p.draw(c, &self.renderer, area, hover)
                    });
                }
            }
            SEC_APPS => {
                if let Some(a) = &self.apps {
                    self.draw_search(c, size);
                    let icons = self.icons.images();
                    let icon = |p: &str| icons.get(p).and_then(|o| o.as_ref());
                    let pane = self.apps_pane();
                    a.table.draw(
                        c,
                        &self.renderer,
                        self.page_area(size),
                        pane.as_ref(),
                        &icon,
                    );
                    if self.note.is_none() {
                        c.text(
                            &utf16(&a.footer()),
                            &self.st.row_sub,
                            Rect::new(x, h - 40.0, w - x - PAD, 30.0),
                            MUTED,
                        );
                    }
                }
            }
            _ => {}
        }
        if let Some(at) = self.sought_at(self.scrolled_area(size)) {
            let view = self.page_area(size).inset(-6.0, -6.0);
            c.clip(view, |c| {
                let at = at.inset(-3.0, -3.0);
                c.stroke_round_rect(at, 14.0_f32.min(at.h / 2.0), ACCENT, 2.5);
            });
        }
        if let Some(Spot::On(hit, at)) = self.spot
            && !self.is_field(hit)
        {
            let view = self.page_area(size).inset(-4.0, 0.0);
            c.clip(view, |c| stops::draw(c, at.offset(0.0, -self.scroll)));
        }

        if let Some((note, error)) = &self.note {
            c.text(
                &utf16(note),
                &self.st.row_sub,
                Rect::new(x, h - 40.0, w - x - PAD, 30.0),
                if *error { RED } else { MUTED },
            );
        }
    }

    /// The search field of the Apps page, right of the title.
    fn draw_search(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let f = Rect::new(size.0 - PAD - 260.0, 34.0, 260.0, 36.0);
        c.fill_round_rect(f, 10.0, CARD);
        c.stroke_ellipse(f.x + 18.0, f.y + 17.0, 5.5, 5.5, MUTED, 1.5);
        c.line(
            (f.x + 22.0, f.y + 21.0),
            (f.x + 25.5, f.y + 24.5),
            MUTED,
            1.6,
        );
        let tr = Rect::new(f.x + 34.0, f.y, f.w - 44.0, f.h);
        if self.query.is_empty() {
            c.text(&utf16("Search apps"), &self.st.body, tr, FAINT);
        } else {
            let q = utf16(&self.query);
            c.text(&q, &self.st.body, tr, TEXT);
            let qw = self.renderer.measure(&q, &self.st.body).min(tr.w);
            c.fill_rect(Rect::new(tr.x + qw + 1.0, f.y + 10.0, 1.5, 16.0), ACCENT);
        }
    }

    fn set_query(&mut self) {
        if let Some(a) = &mut self.apps {
            a.table.set_query(&self.query);
        }
    }
}

struct App {
    /// The first half of a character that comes in two (an emoji).
    halves: Halves,
    model: Model,
    surface: Option<Surface>,
    tracking: bool,
    /// The page is being dragged in (see [`page::Page::press`]).
    dragging: bool,
    caption: crow_ui::caption::Caption,
    /// The registered [`SHOW_SECTION`] message.
    show_section: u32,
    /// The section to start on.
    first: usize,
}

impl App {
    /// A key that goes from one thing to the next, or clicks it; whether it did.
    fn keyed(&mut self, win: Win, m: &Msg) -> bool {
        let model = &mut self.model;
        if m.id == WM_KEYDOWN {
            let plain = !msg::key_down(VK_CONTROL) && !msg::key_down(VK_MENU);
            return plain && !model.finding && model.arrow(m.vkey(), win);
        }
        let c = char::from_u32(m.wparam as u32).unwrap_or_default();
        match c {
            '\t' => {
                model.tab(msg::key_down(VK_SHIFT), win);
                true
            }
            '\r' | ' ' if !model.finding => match model.spot {
                Some(Spot::On(hit, _)) if model.is_field(hit) => false,
                // Held down, it would confirm what it asks.
                Some(_) if m.repeated() => true,
                _ => model.press_spot(win),
            },
            '\u{1b}' if !model.finding && model.typing().is_none() => model.spot.take().is_some(),
            _ => false,
        }
    }

    fn size(win: Win) -> (f32, f32) {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let Some(m) = self.halves.join(m) else {
            return Some(0);
        };
        // The user goes on: what was found needs no showing any more.
        if matches!(m.id, WM_LBUTTONDOWN | WM_MOUSEWHEEL | WM_KEYDOWN)
            && self.model.sought.take().is_some()
        {
            win.invalidate();
        }
        let App { caption, model, .. } = self;
        let control = |x, y| model.hit(Self::size(win), x, y).is_some();
        if let Some(r) = caption.on_message(win, &m, control) {
            return Some(r);
        }
        if matches!(m.id, WM_KEYDOWN | WM_CHAR) && self.keyed(win, &m) {
            win.invalidate();
            return Some(0);
        }
        match m.id {
            id if id == crow_ui::glass::changed() && id != 0 => {
                self.model.opaque = !crow_ui::glass::dress(win);
                win.invalidate();
                Some(0)
            }
            WM_CREATE => {
                if let Err(e) = dwm::set_dark_mode(win.hwnd(), true) {
                    eprintln!("dark mode: {e}");
                }
                if !crow_ui::glass::dress(win) {
                    self.model.opaque = true;
                }
                self.surface = Some(Surface::new(win, Backend::Software));
                // The pages that work off this thread need the window to post to.
                self.model.win = Some(win);
                icons::drawn_in(win);
                self.model.open_section(self.first);
                self.model.note = doing::left_word(WORD).map(|t| (t, true));
                Some(0)
            }
            // What was asked for is done to its end.
            WM_CLOSE => {
                crow_ui::place::keep(win, CLASS);
                self.model.closing.close(win).then_some(0)
            }
            WM_ENDSESSION if m.wparam != 0 => {
                crow_ui::place::keep(win, CLASS);
                Some(0)
            }
            WM_LBUTTONDOWN if self.model.page.is_some() => {
                let size = Self::size(win);
                let (x, y) = m.point();
                let d = win.dpi();
                let (x, y) = (dpi::to_dips(x, d), dpi::to_dips(y, d));
                let area = self.model.scrolled_area(size);
                if self.model.page_area(size).contains(x, y)
                    && let Some((_, p)) = &mut self.model.page
                    && p.press(area, x, y)
                {
                    self.dragging = true;
                    win.set_capture();
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSEMOVE if self.dragging && m.wparam & 0x1 != 0 => {
                let (x, y) = m.point();
                let d = win.dpi();
                let area = self.model.scrolled_area(Self::size(win));
                if let Some((_, p)) = &mut self.model.page {
                    p.drag(area, dpi::to_dips(x, d), dpi::to_dips(y, d));
                }
                win.invalidate();
                Some(0)
            }
            // Let go, or the button came up where it was not seen.
            WM_LBUTTONUP | WM_MOUSEMOVE if self.dragging => {
                self.dragging = false;
                self.model.spot = None;
                win.release_capture();
                if let Some((_, p)) = &mut self.model.page {
                    self.model.note = p.release();
                }
                let size = Self::size(win);
                self.model.scroll_by(0.0, size);
                win.invalidate();
                Some(0)
            }
            page::SCROLL_TO => {
                self.model.scroll = m.wparam as f32;
                self.model.scroll_by(0.0, App::size(win));
                win.invalidate();
                Some(0)
            }
            page::READY => {
                let there = self.model.sought_at(self.model.page_area(Self::size(win)));
                let there = there.is_some();
                self.model.woke();
                // What was found is there by now, or somewhere else.
                if self.model.seek(Self::size(win)) && !there {
                    win.set_timer(TIMER_FOUND, MARKED_MS);
                }
                self.model.find_spot(Self::size(win));
                self.model.closing.settle(win);
                win.invalidate();
                Some(0)
            }
            // The PC helper began or ended something.
            id if id == crow_agent::changed() && id != 0 => {
                if let Some((SEC_AGENTS, p)) = &mut self.model.page {
                    p.refresh();
                    win.invalidate();
                }
                Some(0)
            }
            id if id == self.show_section && id != 0 => {
                if m.wparam < SECTIONS.len() {
                    self.model.open_section(m.wparam);
                    win.invalidate();
                }
                if let Some(t) = self.model.closing.again(win) {
                    self.model.note = Some((t, true));
                }
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_PAINT => {
                let size = Self::size(win);
                self.model.ensure_icons(size, win.dpi());
                let App {
                    model,
                    surface,
                    caption,
                    ..
                } = self;
                match surface.as_mut() {
                    Some(s) => {
                        let r = win.paint(|| {
                            s.draw(&model.renderer, |c| {
                                model.draw(c);
                                caption.draw(c, win);
                            })
                        });
                        if let Ok(Frame::DeviceLost) = r {
                            win.invalidate();
                        }
                    }
                    None => win.paint(|| ()),
                }
                Some(0)
            }
            WM_GETMINMAXINFO => {
                crow_ui::caption::least(win, &m, LEAST);
                None
            }
            WM_SIZE if m.wparam == SIZE_MINIMIZED => {
                if let Some(s) = &mut self.surface {
                    s.release();
                }
                self.model.icons.release();
                self.model.personal.iter().for_each(|p| p.release());
                let pages = self.model.page.iter().chain(&self.model.kept);
                pages.for_each(|(_, p)| p.minimized());
                Some(0)
            }
            WM_SIZE => {
                let size = Self::size(win);
                self.model.scroll_by(0.0, size);
                self.model.scroll_nav(0.0, size);
                self.model.find_spot(size);
                win.invalidate();
                Some(0)
            }
            WM_DPICHANGED => {
                if let Some((l, t, r, b)) = m.dpi_changed_rect() {
                    win.set_rect_px(l, t, r, b);
                }
                win.invalidate();
                Some(0)
            }
            // Something was plugged in, or taken out.
            WM_DEVICECHANGE
                if matches!(self.model.section, SEC_PRINTERS | SEC_AUTOPLAY | SEC_INPUT) =>
            {
                if let Some((_, p)) = &mut self.model.page {
                    p.refresh();
                }
                win.invalidate();
                None
            }
            WM_DISPLAYCHANGE => {
                if let Some((SEC_DOCK | SEC_DISPLAY | SEC_MULTITASK, p)) = &mut self.model.page {
                    p.refresh();
                }
                win.invalidate();
                Some(0)
            }
            WM_MOUSEMOVE => {
                if !self.tracking {
                    win.track_mouse_leave();
                    self.tracking = true;
                }
                let (x, y) = m.point();
                let d = win.dpi();
                let hit = self
                    .model
                    .hit(Self::size(win), dpi::to_dips(x, d), dpi::to_dips(y, d));
                if hit != self.model.hover {
                    self.model.hover = hit;
                    if let Some(a) = &mut self.model.apps {
                        a.table.hover = match hit {
                            Some(Hit::Table(h)) => Some(h),
                            _ => None,
                        };
                    }
                    win.invalidate();
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                if self.model.hover.take().is_some() {
                    win.invalidate();
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                self.model.spot = None;
                let (x, y) = m.point();
                let d = win.dpi();
                if let Some(hit) =
                    self.model
                        .hit(Self::size(win), dpi::to_dips(x, d), dpi::to_dips(y, d))
                {
                    if page::clicked(|| self.model.apply(win, hit)) {
                        win.invalidate();
                    }
                } else {
                    self.model.finding = false;
                    if let Some((_, p)) = &mut self.model.page {
                        p.click_away();
                    }
                    if let Some(p) = &mut self.model.personal {
                        p.done_typing();
                    }
                    win.invalidate();
                }
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_PAGE => {
                if !self.model.tick() {
                    win.kill_timer(TIMER_PAGE);
                }
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_FOUND => {
                win.kill_timer(TIMER_FOUND);
                self.model.sought = None;
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_DISARM => {
                win.kill_timer(TIMER_DISARM);
                self.model.woke();
                win.invalidate();
                Some(0)
            }
            WM_ACTIVATE => {
                // Back from an uninstaller (or anything else): show what changed.
                if (m.wparam & 0xFFFF) as u32 != WA_INACTIVE {
                    if let Some((_, p)) = &mut self.model.page {
                        p.refresh();
                    }
                    match self.model.section {
                        SEC_APPS => {
                            if let Some(a) = &mut self.model.apps {
                                a.refresh();
                            }
                        }
                        SEC_PERSONAL => {
                            if let Some(p) = &mut self.model.personal {
                                p.refresh();
                            }
                        }
                        _ => {}
                    }
                    win.invalidate();
                }
                None
            }
            WM_MOUSEWHEEL => {
                let size = Self::size(win);
                let area = self.model.page_area(size);
                let notches = m.wheel_delta() as f32 / 120.0;
                let (sx, sy) = m.point();
                let (cx, _) = win.screen_to_client(sx, sy);
                if dpi::to_dips(cx, win.dpi()) < SIDEBAR_W {
                    self.model.scroll_nav(notches, size);
                } else if self.model.section == SEC_APPS {
                    if let Some(a) = &mut self.model.apps {
                        a.table.wheel(notches, area);
                    }
                } else if let Some((_, p)) = &mut self.model.page
                    && p.wheel(notches, area)
                {
                } else {
                    let before = self.model.scroll;
                    self.model.scroll_by(notches, size);
                    if self.model.scroll == before {
                        return Some(0);
                    }
                }
                win.invalidate();
                Some(0)
            }
            personal_page::PICKED => {
                if let Some(p) = &mut self.model.personal {
                    p.picked();
                }
                win.invalidate();
                Some(0)
            }
            WM_KEYDOWN if m.vkey() == u16::from(b'F') && msg::key_down(VK_CONTROL) => {
                self.model.finding = true;
                win.invalidate();
                Some(0)
            }
            WM_KEYDOWN if self.model.finding => {
                if !self.model.find_key(m.vkey(), Self::size(win)) {
                    return None;
                }
                win.invalidate();
                Some(0)
            }
            WM_CHAR if self.model.finding => {
                if m.wparam == 0x16 {
                    // Ctrl+V
                    let text = crow_win32::clipboard::get_text(win).unwrap_or_default();
                    text.chars().for_each(|c| self.model.find_char(c));
                } else if let Some(c) = char::from_u32(m.wparam as u32) {
                    self.model.find_char(c);
                }
                win.invalidate();
                Some(0)
            }
            WM_CHAR
                if self.model.section == SEC_PERSONAL
                    && self.model.personal.as_ref().is_some_and(|p| p.typing()) =>
            {
                if let (Some(p), Some(c)) =
                    (&mut self.model.personal, char::from_u32(m.wparam as u32))
                {
                    p.type_char(c);
                }
                win.invalidate();
                Some(0)
            }
            WM_KEYDOWN if self.model.section == SEC_APPS => {
                let k = m.vkey();
                let area = self.model.page_area(Self::size(win));
                let step = match k {
                    _ if k == VK_DOWN.0 => 1,
                    _ if k == VK_UP.0 => -1,
                    _ if k == VK_NEXT.0 => 12,
                    _ if k == VK_PRIOR.0 => -12,
                    _ if k == VK_HOME.0 => -100_000,
                    _ if k == VK_END.0 => 100_000,
                    _ => 0,
                };
                if step != 0 {
                    if let Some(a) = &mut self.model.apps {
                        a.table.step(step, area);
                    }
                } else if k == VK_ESCAPE.0 {
                    self.model.query.clear();
                    self.model.set_query();
                } else {
                    return None;
                }
                win.invalidate();
                Some(0)
            }
            WM_KEYDOWN if self.model.page.is_some() => {
                let area = self.model.page_area(Self::size(win));
                let used = match &mut self.model.page {
                    Some((_, p)) => p.key(m.vkey(), area),
                    None => false,
                };
                if !used {
                    return None;
                }
                win.invalidate();
                Some(0)
            }
            WM_CHAR if self.model.page.is_some() => {
                let c = char::from_u32(m.wparam as u32);
                if let (Some(c), Some((_, p))) = (c, &mut self.model.page) {
                    if c == '\u{16}' {
                        // Ctrl+V
                        let text = crow_win32::clipboard::get_text(win).unwrap_or_default();
                        p.pasted(&text);
                    } else {
                        match p.typed(c) {
                            None if c.is_control() => return Some(0),
                            // Nothing here is typed into: it searches.
                            None => {
                                self.model.finding = true;
                                self.model.find_char(c);
                                win.invalidate();
                                return Some(0);
                            }
                            Some(None) => {}
                            Some(note) => self.model.note = note,
                        }
                    }
                    if p.searches() {
                        self.model.scroll = 0.0;
                    }
                    self.model.scroll_by(0.0, Self::size(win));
                    win.invalidate();
                }
                Some(0)
            }
            WM_CHAR if self.model.section == SEC_APPS => {
                match m.wparam as u32 {
                    0x08 => {
                        self.model.query.pop();
                    }
                    c if c >= 0x20 && c != 0x7F => {
                        if let Some(c) = char::from_u32(c) {
                            self.model.query.push(c);
                        }
                    }
                    _ => return Some(0),
                }
                self.model.set_query();
                win.invalidate();
                Some(0)
            }
            // Typing on a page with nothing to type into searches.
            WM_CHAR => {
                if let Some(c) = char::from_u32(m.wparam as u32)
                    && !c.is_control()
                {
                    self.model.finding = true;
                    self.model.find_char(c);
                    win.invalidate();
                }
                Some(0)
            }
            WM_DESTROY => {
                win.kill_timer(TIMER_DISARM);
                win.kill_timer(TIMER_PAGE);
                win.kill_timer(TIMER_FOUND);
                let model = &mut self.model;
                for (_, p) in model.page.iter_mut().chain(&mut model.kept) {
                    p.closing();
                }
                msg::post_quit(0);
                Some(0)
            }
            _ => None,
        }
    }
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = crow_win32::com::init_sta().ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [flag, path] if flag == "--snapshot" => snapshot(path),
        // Run elevated by the Background page, for one change.
        [flag, name, to] if flag == "--service" => {
            std::process::exit(background_page::command(name, to) as i32);
        }
        // As well, by other pages.
        [flag, date, time] if flag == "--set-clock" => {
            std::process::exit(time_page::set_command(date, time) as i32);
        }
        [flag, what @ ..] if flag == "--net" => {
            std::process::exit(net_admin::command(what) as i32);
        }
        [flag, server] if flag == "--time-server" => {
            std::process::exit(time_page::server_command(server) as i32);
        }
        [flag, to] if flag == "--zone-by-itself" => {
            std::process::exit(time_page::zone_command(to) as i32);
        }
        [flag, what, language] if flag == "--region" => {
            std::process::exit(region_page::command(what, language) as i32);
        }
        [flag, what, a, b] if flag == "--power" => {
            std::process::exit(power_more::command(what, a, b) as i32);
        }
        [flag, what, id, value] if flag == "--sound-device" => {
            std::process::exit(sound_more::command(what, id, value) as i32);
        }
        [flag, file, rest @ ..] if flag == job::ARGUMENT => {
            std::process::exit(job::command(file, rest) as i32);
        }
        // Run by Windows' Task Scheduler.
        [flag] if flag == backup::ARGUMENT => std::process::exit(backup::command() as i32),
        [flag] if flag == "--sync-clock" => std::process::exit(time_page::sync_command() as i32),
        // By the pages about people and security.
        [flag, pipe] if flag == crow_win32::errand::ARGUMENT => {
            std::process::exit(errands::serve(pipe) as i32);
        }
        [flag] if flag == updater::CHECK_FLAG => {
            std::process::exit(updater::daily_command() as i32)
        }
        [flag, root, log] if flag == updater::INSTALL_FLAG => {
            std::process::exit(updater::install_command(root, log) as i32);
        }
        [flag, ids] if flag == "--install-updates" => {
            std::process::exit(update_page::command(ids) as i32);
        }
        [flag, what, rest @ ..] if flag == "--printer" => {
            std::process::exit(printers_page::command(what, rest) as i32);
        }
        [flag, args @ ..] if flag == elevate::FLAG => {
            std::process::exit(elevate::command(args) as i32);
        }
        // What the scheduled task runs.
        [flag] if flag == cleanup::FLAG => {
            cleanup::run();
            Ok(())
        }
        [flag, location, name, to] if flag == "--startup" => {
            std::process::exit(startup_page::command(location, name, to) as i32);
        }
        [] => run(SEC_SYSTEM),
        [flag] if flag == crow_lighting::worker::ARGUMENT => crow_lighting::worker::run(),
        [flag] if flag == crow_fans::worker::ARGUMENT => crow_fans::worker::run(),
        [flag] if flag == crow_fans::worker::KEEP => crow_fans::worker::keep(),
        [flag] if flag == crow_fans::worker::OFF => {
            std::process::exit(i32::from(!crow_fans::worker::off()));
        }
        [flag] if flag == crow_fans::worker::BACK => {
            std::process::exit(i32::from(!crow_fans::worker::give_back_all()));
        }
        [flag] if flag == crow_fans::worker::LIST => {
            fans_page::print();
            Ok(())
        }
        [flag] if flag == fans_page::START => {
            std::process::exit(fans_page::start_command() as i32);
        }
        // One of Windows' themes was opened.
        [flag, file] if flag == "--theme" => {
            let file = std::path::Path::new(file);
            match themes::Theme::import(file) {
                Ok(_) => run(SEC_THEMES),
                Err(e) => Err(crow_win32::Error::new(
                    crow_win32::Error::empty().code(),
                    format!("{}: {e}", file.display()),
                )),
            }
        }
        [flag] if flag == "--lighting-devices" => {
            print_lights();
            Ok(())
        }
        [page] => match section_by_name(page) {
            Some(i) => run(i),
            None => {
                eprintln!("unknown page {page:?}");
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("usage: crowshell-settings [page] | --snapshot out.png");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn print_lights() {
    let s = crow_lighting::survey();
    for d in s.devices {
        let n = match d.lights.len() {
            0 => "lights not counted yet".to_string(),
            n => format!("{n} lights"),
        };
        println!("{} ({:?}, {n}, {}) {}", d.name, d.kind, d.via, d.id);
        if !d.note.is_empty() {
            println!("    {}", d.note);
        }
        if d.windows_too {
            println!("    Windows' Dynamic Lighting sets it too");
        }
    }
    for o in s.others {
        println!(
            "{} ({:?}): not controllable\n    {}",
            o.name, o.kind, o.reason
        );
        if let Some(offer) = o.offer {
            println!("    Settings > Lighting offers: {}", offer.label);
        }
    }
}

/// The registered message an open Settings window takes to switch to a section (`wparam`).
const SHOW_SECTION: &str = "CrowShell.Settings.ShowSection";

/// Other names of sections (letters and digits only).
const NAMES: [(&str, usize); 11] = [
    ("powerplans", SEC_PLANS),
    ("printers", SEC_PRINTERS),
    ("scanners", SEC_PRINTERS),
    ("controlpanel", SEC_SYSTEM),
    ("uac", SEC_PRIVACY),
    ("credentials", SEC_PASSWORDS),
    ("antivirus", SEC_DEFENDER),
    ("bitlocker", SEC_ENCRYPTION),
    ("restore", SEC_RECOVERY),
    ("clipboard", SEC_TYPING),
    ("developers", SEC_DEVELOPER),
];

/// A section by a name such as "bluetooth", "windows-update" or "mouse": letters and digits
/// compared, the start of a section's name is enough (pure; unit tested).
fn section_by_name(name: &str) -> Option<usize> {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let want = norm(name);
    if want.is_empty() {
        return None;
    }
    SECTIONS
        .iter()
        .position(|(_, label)| norm(label) == want)
        .or_else(|| {
            SECTIONS
                .iter()
                .position(|(_, label)| norm(label).starts_with(&want))
        })
        .or_else(|| NAMES.iter().find(|(n, _)| *n == want).map(|n| n.1))
}

/// Starts one of CrowShell's programs, next to this one.
fn open_ours(exe: &str) -> page::Note {
    open_ours_with(exe, "")
}

fn open_ours_with(exe: &str, args: &str) -> page::Note {
    let path = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join(exe)))
        .filter(|p| p.is_file());
    let Some(path) = path else {
        return Some((format!("{exe} is not next to Settings."), true));
    };
    crow_win32::shell::run(&path.to_string_lossy(), args)
        .err()
        .map(|e| (format!("Can't start it: {}", e.message()), true))
}

/// Shows another section of this window.
fn go(win: Win, section: usize) {
    win.post(msg::register(SHOW_SECTION), section, 0);
}

/// Tells the dock and the apps the settings file changed.
fn tell_dock() {
    crow_ui::glass::tell();
}

fn run(section: usize) -> crow_win32::Result<()> {
    // One Settings window: an open one switches to the page asked for and comes forward (but
    // never in a check, which would pull the user out of what they are doing).
    let show_section = msg::register(SHOW_SECTION);
    let checking = std::env::var_os("CROWSHELL_TEST_MONITOR").is_some();
    if let Some(open) = Hwnd::find_by_class(CLASS).filter(|_| !checking) {
        open.post(show_section, section, 0);
        open.activate();
        return Ok(());
    }
    // A check has a window of its own, which the user's never meets.
    let class = WindowClass::register(if checking { CHECK_CLASS } else { CLASS })?;
    let opts = WindowOptions {
        title: "Settings".into(),
        kind: Default::default(),
        width_dips: 1180.0,
        height_dips: 760.0,
        no_redirection_bitmap: false,
    };
    let model = Model::new()?;
    let app = App {
        halves: Halves::default(),
        caption: crow_ui::caption::Caption::new(&model.renderer, TITLE_H)?,
        model,
        surface: None,
        tracking: false,
        dragging: false,
        show_section,
        first: section,
    };
    // CROWSHELL_TEST_MONITOR=secondary: open on the other display without taking focus, so
    // automated checks never pull the user out of what they are doing; without one, not at all.
    let test_area = match crow_win32::monitor::test_area() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return Ok(());
        }
    };
    let window = Window::create(&class, &opts, Box::new(app))?;
    match test_area {
        Some(area) => window.show_inactive_in(area),
        None => crow_ui::place::show(&window, CLASS),
    }
    let code = msg::run_message_loop();
    drop(window);
    crow_win32::process::exit_now(code as u32)
}

/// Renders a section offscreen (CROWSHELL_SNAPSHOT_SECTION=wifi and so on) for design review,
/// scrolled by CROWSHELL_SNAPSHOT_SCROLL.
/// CROWSHELL_SNAPSHOT_DISPLAY_DEMO shows the Display page's countdown and rate list (nothing
/// is changed).
fn snapshot(path: &str) -> crow_win32::Result<()> {
    let section = std::env::var("CROWSHELL_SNAPSHOT_SECTION")
        .ok()
        .and_then(|v| section_by_name(&v))
        .unwrap_or(0);
    let mut m = Model::new()?;
    m.opaque = crow_ui::shot::looks();
    m.open_section(section);
    if let Some((_, p)) = &mut m.page {
        p.settle();
    }
    // CROWSHELL_SNAPSHOT_WIFI_DEMO: the Wi-Fi page with made-up networks (nothing is read or
    // changed), a password being typed for the second one.
    if std::env::var_os("CROWSHELL_SNAPSHOT_WIFI_DEMO").is_some() {
        let mut p = wifi_page::WifiPage::new(None);
        use crow_win32::wifi::{Network, Security};
        let net = |ssid: &str, signal, security, connected, profile: bool, aps| Network {
            ssid: ssid.into(),
            signal,
            security,
            connected,
            profile: profile.then(|| ssid.to_string()),
            access_points: aps,
        };
        p.set_demo(
            "Qualcomm FastConnect 7800 Wi-Fi 7",
            vec![
                net("Crow's Nest", 92, Security::Wpa3Personal, true, true, 3),
                net("Neighbor 5G", 61, Security::Wpa2Personal, false, false, 1),
                net("Cafe Guest", 44, Security::Open, false, true, 2),
                net("Office", 30, Security::Enterprise, false, false, 1),
                net(
                    "Printer-DIRECT",
                    12,
                    Security::Wpa2Personal,
                    false,
                    false,
                    1,
                ),
            ],
            Some("Neighbor 5G"),
        );
        m.page = Some((SEC_WIFI, Box::new(page::ListPage::new(&m.renderer, p)?)));
    }
    // CROWSHELL_SNAPSHOT_UPDATE=idle, checking, newer, current, none, private, limited,
    // offline, noasset, nosum, downloading, installing, failed or daily: About's updates in
    // that state (nothing is asked of GitHub).
    if let Ok(state) = std::env::var("CROWSHELL_SNAPSHOT_UPDATE") {
        let mut source = about_page::AboutPage::new(None);
        source.demo(&state);
        m.section = SEC_ABOUT;
        m.page = Some((
            SEC_ABOUT,
            Box::new(page::ListPage::new(&m.renderer, source)?),
        ));
    }
    // CROWSHELL_SNAPSHOT_VPN_DEMO: made-up connections, one being added.
    if std::env::var_os("CROWSHELL_SNAPSHOT_VPN_DEMO").is_some() {
        let mut source = vpn_page::VpnPage::new(None);
        source.demo();
        m.page = Some((SEC_VPN, Box::new(page::ListPage::new(&m.renderer, source)?)));
    }
    // CROWSHELL_SNAPSHOT_BLUETOOTH_DEMO: a device being added, which asks for its PIN.
    if std::env::var_os("CROWSHELL_SNAPSHOT_BLUETOOTH_DEMO").is_some() {
        let mut source = bluetooth_page::BluetoothPage::new(None);
        source.demo(crow_win32::pairing::Wants::Pin);
        m.page = Some((
            SEC_BLUETOOTH,
            Box::new(page::ListPage::new(&m.renderer, source)?),
        ));
        m.woke();
    }
    // CROWSHELL_SNAPSHOT_KEYBOARD_DEMO=1, does, hold, dynamic, snaptap, lights, colors or
    // keyboard: a made-up keyboard.
    if let Ok(tab) = std::env::var("CROWSHELL_SNAPSHOT_KEYBOARD_DEMO") {
        let p = keyboard_page::KeyboardPage::demo(&m.renderer, &tab)?;
        m.section = SEC_KEYBOARD;
        m.page = Some((SEC_KEYBOARD, Box::new(p)));
    }
    // CROWSHELL_SNAPSHOT_PLANS=settings, processor, search, edit, compare, new or auto: the
    // power plan maker there.
    if let Ok(what) = std::env::var("CROWSHELL_SNAPSHOT_PLANS") {
        let p = plans_page::PlansPage::picture(&m.renderer, &what)?;
        m.section = SEC_PLANS;
        m.page = Some((SEC_PLANS, Box::new(p)));
    }
    // CROWSHELL_SNAPSHOT_PEOPLE_DEMO: the pages about people and security, with made-up things.
    if std::env::var_os("CROWSHELL_SNAPSHOT_PEOPLE_DEMO").is_some() {
        let r = &m.renderer;
        let made: Option<Box<dyn page::Page>> = match section {
            SEC_USERS => {
                let mut p = users_page::UsersPage::new(None);
                p.demo();
                Some(Box::new(page::ListPage::new(r, p)?))
            }
            SEC_PASSWORDS => {
                let mut p = passwords_page::PasswordsPage::new(None);
                p.demo();
                Some(Box::new(page::ListPage::new(r, p)?))
            }
            SEC_PERMISSIONS => {
                let mut p = permissions_page::PermissionsPage::new(None);
                p.demo();
                Some(Box::new(page::ListPage::new(r, p)?))
            }
            SEC_ENCRYPTION => {
                let mut p = encryption_page::EncryptionPage::new(None);
                p.demo();
                Some(Box::new(page::ListPage::new(r, p)?))
            }
            _ => None,
        };
        if let Some(p) = made {
            m.page = Some((section, p));
        }
    }
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = crow_ui::shot::size((1180.0, 760.0));
    let area = m.page_area(size);
    let scroll = std::env::var("CROWSHELL_SNAPSHOT_SCROLL").ok();
    if let Some(n) = scroll.and_then(|v| v.parse::<f32>().ok()) {
        m.scroll_by(-n / 64.0, size);
        m.scroll_nav(-n / 64.0, size);
    }
    if let Some(a) = &mut m.apps {
        a.table.step(3, area);
        a.table.hover = Some(table::Hit::Row(6));
    }
    // CROWSHELL_SNAPSHOT_FIND: what is typed into the search box.
    if let Ok(q) = std::env::var("CROWSHELL_SNAPSHOT_FIND") {
        m.set_find(q);
        m.finding = true;
    }
    // CROWSHELL_SNAPSHOT_FOUND: what is searched for, whose first find is opened.
    if let Ok(q) = std::env::var("CROWSHELL_SNAPSHOT_FOUND") {
        m.set_find(q);
        m.open_found(0);
        if let Some((_, p)) = &mut m.page {
            p.settle();
        }
        println!("found: {}", m.seek(size));
    }
    // CROWSHELL_SNAPSHOT_TAB=3: what Tab comes to fourth.
    if let Ok(n) = std::env::var("CROWSHELL_SNAPSHOT_TAB") {
        let begun = std::time::Instant::now();
        let stops = m.stops(size);
        println!("Tab: {} stops, in {:?}", stops.len(), begun.elapsed());
        let at = n.parse().ok().and_then(|n: usize| stops.get(n));
        m.spot = at.map(|s| Spot::On(s.0, s.1));
    }
    m.ensure_icons(size, d);
    let (w, h) = (dpi::to_px(size.0, d) as u32, dpi::to_px(size.1, d) as u32);
    m.renderer.snapshot(w, h, d, path, |c| m.draw(c))?;
    println!("settings snapshot {path}: section {}", m.section);
    Ok(())
}

/// "3d 4h 12m", "4h 12m" or "12m".
pub fn uptime_text(ms: u64) -> String {
    let m = ms / 60_000;
    let (d, h, m) = (m / 1440, (m / 60) % 24, m % 60);
    match (d, h) {
        (0, 0) => format!("{m}m"),
        (0, _) => format!("{h}h {m}m"),
        _ => format!("{d}d {h}h {m}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::{SEC_BLUETOOTH, SEC_DISPLAY, SEC_INPUT, SEC_UPDATE, SEC_WIFI, section_by_name};

    #[test]
    fn pages_by_name() {
        assert_eq!(section_by_name("bluetooth"), Some(SEC_BLUETOOTH));
        assert_eq!(section_by_name("wifi"), Some(SEC_WIFI));
        assert_eq!(section_by_name("Display"), Some(SEC_DISPLAY));
        assert_eq!(section_by_name("windows-update"), Some(SEC_UPDATE));
        assert_eq!(section_by_name("mouse"), Some(SEC_INPUT));
        // The names other apps, and `crow_win32::explorerless`, ask for.
        for name in [
            "about",
            "accessibility",
            "account",
            "aero-glass",
            "agents",
            "apps",
            "background",
            "date",
            "default-apps",
            "dock",
            "screensaver",
            "sounds",
            "mouse-pointers",
            "themes",
            "fonts",
            "language",
            "network",
            "night-light",
            "notifications",
            "personalization",
            "power",
            "printers",
            "privacy",
            "sound",
            "startup",
            "storage",
            "system",
            "vpn",
            "app-permissions",
            "autoplay",
            "backup",
            "drive-encryption",
            "experience-index",
            "fans",
            "firewall",
            "game-controllers",
            "gaming",
            "recovery",
            "remote-desktop",
            "saved-passwords",
            "sharing",
            "speech",
            "system-properties",
            "troubleshooting",
            "users",
            "virus-protection",
            "windows-features",
            "lock-screen",
            "desktop",
            "typing",
            "for-developers",
            "cameras",
            "search-index",
            "windows-tools",
            "clipboard",
        ] {
            assert!(section_by_name(name).is_some(), "{name}");
        }
        // Where Windows' own pages are sent.
        for name in crow_win32::instead::settings_pages() {
            assert!(section_by_name(name).is_some(), "{name}");
        }
        assert_eq!(section_by_name("nope"), None);
        assert_eq!(section_by_name(""), None);
    }
}
