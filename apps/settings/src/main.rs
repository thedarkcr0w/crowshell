//! CrowShell Settings (spec §8): the shell's own settings, and shortcuts to the Windows settings
//! pages people need most.
//!
//! - **System**: what this PC is (Windows edition and build, device name, processor, memory,
//!   graphics, motherboard and BIOS, displays with their model names, drives), "Copy specs".
//! - **Display**: the displays as arranged; resolution, refresh rate, orientation, main display
//!   and HDR for each, with a 15-second "Keep these display settings?" countdown that goes
//!   back to the old setting unless kept. Scale is read only (no documented API sets it).
//! - **Apps**: installed programs from the Uninstall registry keys, searchable and sortable,
//!   with the program's own uninstaller behind a second click.
//! - **Default apps**: the app that opens web links, mail, PDFs, pictures, video, music, text
//!   and archives, and "Change" for each (Windows' own chooser; nothing is written by us).
//! - **Sound**: output and input devices (default marked) and the apps playing, each with a
//!   level slider and mute.
//! - **Mouse & keyboard**: primary button, pointer speed, enhance pointer precision, wheel
//!   scrolling, scrolling inactive windows, double-click speed, key repeat delay and rate.
//! - **Bluetooth & devices**: Bluetooth on or off, paired devices with their connection state,
//!   Remove (two clicks), Add device (Windows' pairing flow); read and changed on a worker.
//! - **Wi-Fi**: the radio, networks in range with signal and security, Connect (saved
//!   networks at once, new ones with the password typed here), Disconnect, Forget (two
//!   clicks); work and school networks open Windows' own flyout. On a worker.
//! - **Network**: adapters with link speed, addresses, gateway, DNS and MAC; Copy.
//! - **Power**: status, power plan, screen and sleep timeouts, lock / sign out / sleep /
//!   restart / shut down (the last three need a second click).
//! - **Storage**: drives and how full they are; cleanup of temporary files (older than a day)
//!   and crash dumps, Recycle Bin and Downloads sizes (measured and cleaned on a worker).
//! - **Personalization**: light or dark mode for apps and for Windows, transparency, accent
//!   color, and a wallpaper grid (a click applies it to every monitor).
//! - **Lighting**: the PC's RGB lights, all together or one device at a time (`lighting_page`).
//! - **Accessibility**: Sticky, Filter and Toggle keys and their shortcuts, animation effects,
//!   always-underlined access keys, how long notifications stay.
//! - **Date & time**: the time now, the time zone (Windows' list) and automatic daylight
//!   saving; setting the clock itself opens Windows Settings (it needs administrator rights).
//! - **Windows Update**: updates waiting to install and the update history (Windows Update
//!   Agent, on a worker); installing opens Windows Update (it needs administrator rights).
//! - **Dock**: which display it lives on, whether it replaces the Windows taskbar, tooltips and
//!   window previews. Saved to the user's settings file on every change; the running dock is
//!   told to re-read it (registered message `CrowShell.SettingsChanged`).
//! - **Windows settings**: shortcuts to the Windows pages CrowShell doesn't cover itself
//!   (VPN and proxy, accounts, privacy, notifications, gaming, accessibility, language, night
//!   light).
//! - **About**.
//!
//! ```text
//! crowshell-settings                    # open the window
//! crowshell-settings bluetooth          # open it on a page (any section name: display,
//!                                       # sound, network, windows-update, ...); an open
//!                                       # Settings window switches to it instead
//! crowshell-settings --lighting         # no window: keeps the RGB lights as set, until
//!                                       # lighting is turned off (crow_lighting::worker)
//! crowshell-settings --lighting-devices # prints the devices with lights; only reads
//! crowshell-settings --snapshot out.png # render offscreen (CROWSHELL_SNAPSHOT_SECTION=0..17)
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod access_page;
mod apps_page;
mod bluetooth_page;
mod defaults_page;
mod display_page;
mod fonts_page;
mod glass_page;
mod input_page;
mod lighting_page;
mod lighting_pictures;
mod lists;
mod network_page;
mod page;
mod personal_page;
mod power_page;
mod search;
mod sound_page;
mod storage_page;
mod system;
mod time_page;
mod update_page;
mod wifi_page;

use std::collections::HashMap;
use std::process::ExitCode;

use crow_config::{DockDisplay, Settings};
use crow_render::{
    Align, Backend, Canvas, Color, Frame, Image, Pixels, Rect, Renderer, Surface, TextStyle,
};
use crow_theme::window::{BASE_OPAQUE, CARD, CARD_HOVER, SIDEBAR_TINT};
use crow_theme::{ACCENT, FAINT, FONT, FONT_DISPLAY, FONT_ICONS, MUTED, RED, TEXT};
use crow_ui::table;
use crow_win32::dwm;
use crow_win32::monitor::{self, MonitorRects};
use crow_win32::msg::{self, *};
use crow_win32::{Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowOptions, console, dpi};

const CLASS: &str = "CrowShell.Settings";
const DOCK_CLASS: &str = "CrowShell.Dock";
/// The name of this user's sign-in (Run) entry for CrowShell.
const RUN_NAME: &str = "CrowShell";

const SIDEBAR_W: f32 = 220.0;
const PAD: f32 = 28.0;
const ROW_H: f32 = 68.0;
const ROW_GAP: f32 = 8.0;
const NAV_ROW: f32 = 34.0;
/// Where the list of sections starts, under the search box.
const NAV_Y: f32 = 94.0;
/// The part of the window's top it is dragged by.
const TITLE_H: f32 = 44.0;
const FOUND_ROW: f32 = 46.0;
const CONTENT_W: f32 = 600.0;

const SECTIONS: [(char, &str); 24] = [
    ('\u{E7F8}', "System"),
    ('\u{E7F4}', "Display"),
    ('\u{E706}', "Night light"),
    ('\u{E71D}', "Apps"),
    ('\u{E7AC}', "Default apps"),
    ('\u{E767}', "Sound"),
    ('\u{E962}', "Mouse & keyboard"),
    ('\u{E702}', "Bluetooth & devices"),
    ('\u{E749}', "Printers"),
    ('\u{E701}', "Wi-Fi"),
    ('\u{E839}', "Network"),
    ('\u{E945}', "Power"),
    ('\u{EDA2}', "Storage"),
    ('\u{E771}', "Personalization"),
    ('\u{EA80}', "Lighting"),
    ('\u{E81E}', "Aero-glass"),
    ('\u{E8D2}', "Fonts"),
    ('\u{E776}', "Accessibility"),
    ('\u{E77B}', "Account"),
    ('\u{E787}', "Date & time"),
    ('\u{E895}', "Windows Update"),
    ('\u{E75B}', "Dock"),
    ('\u{E713}', "Windows settings"),
    ('\u{E946}', "About"),
];

/// Windows settings shortcuts for what CrowShell Settings doesn't cover itself: glyph, title,
/// description, `ms-settings:` page.
const LINKS: [(char, &str, &str, &str); 5] = [
    (
        '\u{E701}',
        "VPN & proxy",
        "VPN connections, proxy, mobile hotspot",
        "ms-settings:network-vpn",
    ),
    (
        '\u{E72E}',
        "Privacy & security",
        "App permissions, Windows Security",
        "ms-settings:privacy",
    ),
    (
        '\u{EA8F}',
        "Notifications",
        "Which apps notify, do not disturb",
        "ms-settings:notifications",
    ),
    (
        '\u{E7FC}',
        "Gaming",
        "Game Mode, Game Bar, captures",
        "ms-settings:gaming-gamebar",
    ),
    (
        '\u{E775}',
        "Language & region",
        "Display language, keyboards, formats",
        "ms-settings:regionlanguage",
    ),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Toggle {
    StartAtSignIn,
    ReplaceTaskbar,
    Tooltips,
    Previews,
    PcInfo,
    WinKey,
    AllDisplays,
    WithoutExplorer,
}

const SEC_SYSTEM: usize = 0;
const SEC_DISPLAY: usize = 1;
const SEC_NIGHT: usize = 2;
const SEC_APPS: usize = 3;
const SEC_DEFAULTS: usize = 4;
const SEC_SOUND: usize = 5;
const SEC_INPUT: usize = 6;
const SEC_BLUETOOTH: usize = 7;
const SEC_PRINTERS: usize = 8;
const SEC_WIFI: usize = 9;
const SEC_NETWORK: usize = 10;
const SEC_POWER: usize = 11;
const SEC_STORAGE: usize = 12;
const SEC_PERSONAL: usize = 13;
const SEC_LIGHTING: usize = 14;
const SEC_GLASS: usize = 15;
const SEC_FONTS: usize = 16;
const SEC_ACCESS: usize = 17;
const SEC_ACCOUNT: usize = 18;
const SEC_TIME: usize = 19;
const SEC_UPDATE: usize = 20;
const SEC_DOCK: usize = 21;
const SEC_LINKS: usize = 22;
const SEC_ABOUT: usize = 23;
const TIMER_DISARM: usize = 1;
/// One second of the display page's "Keep these display settings?" countdown; runs only while
/// a change waits to be kept (at most `display_page::KEEP_SECONDS` ticks), then is killed.
const TIMER_REVERT: usize = 2;
/// Content starts below the page title.
const PAGE_Y: f32 = 92.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Nav(usize),
    System(system::Hit),
    Table(table::Hit),
    Sound(sound_page::Hit),
    Net(network_page::Hit),
    Power(power_page::Hit),
    Screen(display_page::Hit),
    Input(input_page::Hit),
    Storage(storage_page::Hit),
    Bluetooth(bluetooth_page::Hit),
    Wifi(wifi_page::Hit),
    Defaults(defaults_page::Hit),
    Update(update_page::Hit),
    Time(time_page::Hit),
    Access(access_page::Hit),
    Personal(personal_page::Hit),
    /// The search box, its clear button, and one of what was found.
    Find,
    FindClear,
    Found(usize),
    /// Something on a [`page::Page`].
    Page(usize),
    Display(DockDisplay),
    Toggle(Toggle),
    Link(usize),
}

struct Styles {
    nav: TextStyle,
    glyph: TextStyle,
    glyph_big: TextStyle,
    clear: TextStyle,
    title: TextStyle,
    row_title: TextStyle,
    row_sub: TextStyle,
    pill: TextStyle,
    body: TextStyle,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct Model {
    renderer: Renderer,
    st: Styles,
    section: usize,
    settings: Settings,
    monitors: Vec<(MonitorRects, bool)>,
    hover: Option<Hit>,
    note: Option<(String, bool)>,
    /// This user's sign-in entry for CrowShell exists (read from the registry).
    start_at_sign_in: bool,
    opaque: bool,
    system: Option<system::SystemPage>,
    apps: Option<apps_page::AppsPage>,
    query: String,
    copied: bool,
    icons: HashMap<String, Option<Image>>,
    sound: Option<sound_page::SoundPage>,
    network: Option<network_page::NetworkPage>,
    net_copied: Option<usize>,
    power: Option<power_page::PowerPage>,
    personal: Option<personal_page::PersonalPage>,
    display: Option<display_page::DisplayPage>,
    input: Option<input_page::InputPage>,
    storage: Option<storage_page::StoragePage>,
    bluetooth: Option<bluetooth_page::BluetoothPage>,
    wifi: Option<wifi_page::WifiPage>,
    defaults: Option<defaults_page::DefaultsPage>,
    update: Option<update_page::UpdatePage>,
    time: Option<time_page::TimePage>,
    /// The open section, when it is one of the simpler pages.
    page: Option<(usize, Box<dyn page::Page>)>,
    /// What is searched for; typing goes there while `finding`.
    find: String,
    finding: bool,
    found: Vec<search::Found>,
    /// The one Enter opens.
    found_at: usize,
    /// How far the list of sections is scrolled.
    nav_scroll: f32,
    access: Option<access_page::AccessPage>,
    /// The window, once it exists (pages with workers post to it).
    win: Option<Win>,
    /// Vertical scroll of the System, Sound and Network pages.
    scroll: f32,
}

impl Model {
    fn new() -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            nav: r.text_style(FONT, 13.0, N, Align::Leading)?,
            glyph: r.text_style(FONT_ICONS, 15.0, N, Align::Center)?,
            glyph_big: r.text_style(FONT_ICONS, 20.0, N, Align::Center)?,
            clear: r.text_style(FONT_ICONS, 10.0, N, Align::Center)?,
            title: r.text_style(FONT_DISPLAY, 26.0, S, Align::Leading)?,
            row_title: r.text_style(FONT, 13.5, S, Align::Leading)?,
            row_sub: r.text_style(FONT, 11.5, N, Align::Leading)?,
            pill: r.text_style(FONT, 12.0, S, Align::Center)?,
            body: r.text_style(FONT, 12.5, N, Align::Leading)?,
        };
        Ok(Self {
            renderer: r,
            st,
            section: 0,
            settings: Settings::load(),
            monitors: monitor::all(),
            hover: None,
            note: None,
            start_at_sign_in: crow_win32::startup::user_run(RUN_NAME).is_some(),
            opaque: false,
            system: None,
            apps: None,
            query: String::new(),
            copied: false,
            icons: HashMap::new(),
            sound: None,
            network: None,
            net_copied: None,
            power: None,
            personal: None,
            display: None,
            input: None,
            storage: None,
            bluetooth: None,
            wifi: None,
            defaults: None,
            update: None,
            time: None,
            page: None,
            find: String::new(),
            finding: false,
            found: Vec::new(),
            found_at: 0,
            nav_scroll: 0.0,
            access: None,
            win: None,
            scroll: 0.0,
        })
        .map(|mut m| {
            m.open_section(SEC_SYSTEM);
            m
        })
    }

    /// Shows a section, reading its data the first time.
    fn open_section(&mut self, i: usize) {
        self.section = i;
        self.note = None;
        self.copied = false;
        self.net_copied = None;
        self.scroll = 0.0;
        if i == SEC_SOUND {
            match &mut self.sound {
                Some(p) => p.refresh(),
                None => self.sound = sound_page::SoundPage::new(&self.renderer).ok(),
            }
        }
        if i == SEC_POWER {
            match &mut self.power {
                Some(p) => p.refresh(),
                None => self.power = power_page::PowerPage::new(&self.renderer).ok(),
            }
        }
        if i == SEC_PERSONAL {
            match &mut self.personal {
                Some(p) => p.refresh(),
                None => self.personal = personal_page::PersonalPage::new(&self.renderer).ok(),
            }
        }
        if i == SEC_ACCESS {
            match &mut self.access {
                Some(p) => p.refresh(),
                None => self.access = access_page::AccessPage::new(&self.renderer).ok(),
            }
        }
        if self.page.as_ref().is_none_or(|(of, _)| *of != i) {
            self.page = self.make_page(i).map(|p| (i, p));
            if let (Some((_, p)), Some(win)) = (&mut self.page, self.win) {
                p.window(win);
            }
        } else if let Some((_, p)) = &mut self.page {
            p.refresh();
        }
        if i == SEC_TIME {
            match &mut self.time {
                Some(p) => p.refresh(),
                None => self.time = time_page::TimePage::new(&self.renderer).ok(),
            }
        }
        if i == SEC_UPDATE && self.update.is_none() {
            self.update = update_page::UpdatePage::new(&self.renderer, self.win).ok();
        }
        if i == SEC_DEFAULTS {
            match &mut self.defaults {
                Some(p) => p.refresh(),
                None => {
                    self.defaults = defaults_page::DefaultsPage::new(&self.renderer, self.win).ok()
                }
            }
        }
        if i == SEC_BLUETOOTH {
            match &mut self.bluetooth {
                Some(p) => p.refresh(),
                None => {
                    self.bluetooth =
                        bluetooth_page::BluetoothPage::new(&self.renderer, self.win).ok()
                }
            }
        }
        if i == SEC_WIFI {
            match &mut self.wifi {
                Some(p) => p.refresh(),
                None => self.wifi = wifi_page::WifiPage::new(&self.renderer, self.win).ok(),
            }
        }
        if i == SEC_STORAGE {
            match &mut self.storage {
                Some(p) => p.refresh(),
                None => {
                    self.storage = storage_page::StoragePage::new(&self.renderer, self.win).ok()
                }
            }
        }
        if i == SEC_INPUT {
            match &mut self.input {
                Some(p) => p.refresh(),
                None => self.input = input_page::InputPage::new(&self.renderer).ok(),
            }
        }
        if i == SEC_DISPLAY {
            match &mut self.display {
                Some(p) => p.refresh(),
                None => self.display = display_page::DisplayPage::new(&self.renderer).ok(),
            }
        }
        if i == SEC_NETWORK {
            match &mut self.network {
                Some(p) => p.refresh(),
                None => self.network = network_page::NetworkPage::new(&self.renderer).ok(),
            }
        }
        if i == SEC_SYSTEM && self.system.is_none() {
            self.system = system::SystemPage::new(&self.renderer).ok();
        }
        if i == SEC_APPS && self.apps.is_none() {
            match apps_page::AppsPage::open(&self.renderer) {
                Ok(mut a) => {
                    a.table.set_query(&self.query);
                    self.apps = Some(a);
                }
                Err(e) => self.note = Some((format!("Can't show apps: {e}"), true)),
            }
        }
    }

    fn make_page(&self, section: usize) -> Option<Box<dyn page::Page>> {
        let r = &self.renderer;
        Some(match section {
            SEC_NIGHT => Box::new(page::ListPage::new(r, lists::Night).ok()?),
            SEC_GLASS => Box::new(glass_page::GlassPage::new(r).ok()?),
            SEC_LIGHTING => Box::new(lighting_page::LightingPage::new(r).ok()?),
            SEC_PRINTERS => Box::new(page::ListPage::new(r, lists::Printers::default()).ok()?),
            SEC_ACCOUNT => Box::new(page::ListPage::new(r, lists::Account).ok()?),
            SEC_FONTS => Box::new(fonts_page::FontsPage::new(r).ok()?),
            _ => return None,
        })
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
            SEC_SOUND => self.sound.as_ref().map_or(0.0, |p| p.content_height()),
            SEC_NETWORK => self.network.as_ref().map_or(0.0, |p| p.content_height()),
            SEC_POWER => self.power.as_ref().map_or(0.0, |p| p.content_height(area)),
            SEC_DISPLAY => self
                .display
                .as_ref()
                .map_or(0.0, |p| p.content_height(area)),
            SEC_INPUT => self.input.as_ref().map_or(0.0, |p| p.content_height(area)),
            SEC_STORAGE => self
                .storage
                .as_ref()
                .map_or(0.0, |p| p.content_height(area)),
            SEC_BLUETOOTH => self
                .bluetooth
                .as_ref()
                .map_or(0.0, |p| p.content_height(area)),
            SEC_DEFAULTS => self
                .defaults
                .as_ref()
                .map_or(0.0, |p| p.content_height(area)),
            SEC_WIFI => self.wifi.as_ref().map_or(0.0, |p| p.content_height(area)),
            SEC_UPDATE => self.update.as_ref().map_or(0.0, |p| p.content_height(area)),
            SEC_TIME => self.time.as_ref().map_or(0.0, |p| p.content_height(area)),
            SEC_ACCESS => self.access.as_ref().map_or(0.0, |p| p.content_height(area)),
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
        }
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
            .clamp((top + FOUND_ROW - room).max(0.0), top);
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
            SECTIONS.len() as f32 * NAV_ROW
        } else {
            self.found.len() as f32 * FOUND_ROW
        };
        let max = (NAV_Y + list + 8.0 - size.1).max(0.0);
        self.nav_scroll = (self.nav_scroll - notches * 64.0).clamp(0.0, max);
    }

    fn scroll_by(&mut self, notches: f32, size: (f32, f32)) {
        let max = (self.content_height(size) - self.page_area(size).h).max(0.0);
        self.scroll = (self.scroll - notches * 64.0).clamp(0.0, max);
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
        let paths: Vec<String> = match (self.section, &self.apps, &self.sound) {
            (SEC_APPS, Some(a), _) => a
                .table
                .visible(area)
                .filter_map(|r| r.icon.clone())
                .collect(),
            (SEC_SOUND, _, Some(s)) => s.icon_paths(),
            (SEC_DEFAULTS, ..) => self
                .defaults
                .as_ref()
                .map(|p| p.icon_paths())
                .unwrap_or_default(),
            _ => return,
        };
        for p in paths {
            let key = p.to_lowercase();
            if self.icons.contains_key(&key) {
                continue;
            }
            let img = crow_win32::files::icon(&p, px).and_then(|b| {
                let scale = dpi::BASE_DPI as f32 * b.width as f32 / 20.0;
                let pixels = Pixels {
                    width: b.width,
                    height: b.height,
                    data: b.data,
                };
                self.renderer.image_from_pixels(&pixels, scale).ok()
            });
            self.icons.insert(key, img);
        }
    }

    fn content_x(&self) -> f32 {
        SIDEBAR_W + PAD
    }

    fn row(&self, i: usize, size: (f32, f32)) -> Rect {
        let w = (size.0 - self.content_x() - PAD).min(CONTENT_W + 200.0);
        Rect::new(
            self.content_x(),
            92.0 + i as f32 * (ROW_H + ROW_GAP),
            w,
            ROW_H,
        )
    }

    fn display_options(&self) -> Vec<(DockDisplay, String)> {
        let mut v = vec![
            (DockDisplay::Primary, "Primary".to_string()),
            (DockDisplay::Largest, "Largest".to_string()),
        ];
        for (i, (m, _)) in self.monitors.iter().enumerate() {
            v.push((
                DockDisplay::Index(i),
                format!("{}×{}", m.monitor.width(), m.monitor.height()),
            ));
        }
        v
    }

    /// Pills of the display chooser, right-aligned in row 0.
    fn display_pills(&self, size: (f32, f32)) -> Vec<(DockDisplay, Rect)> {
        let r = self.row(0, size);
        let opts = self.display_options();
        let widths: Vec<f32> = opts
            .iter()
            .map(|(_, l)| self.renderer.measure(&utf16(l), &self.st.pill) + 24.0)
            .collect();
        let total: f32 = widths.iter().sum::<f32>() + 4.0 * (opts.len() - 1) as f32;
        let mut x = r.right() - 16.0 - total;
        opts.into_iter()
            .zip(widths)
            .map(|((d, _), w)| {
                let p = Rect::new(x, r.y + (ROW_H - 30.0) / 2.0, w, 30.0);
                x += w + 4.0;
                (d, p)
            })
            .collect()
    }

    fn toggles(&self) -> [(Toggle, &'static str, &'static str, bool); 8] {
        let s = &self.settings;
        [
            (
                Toggle::StartAtSignIn,
                "Start CrowShell when I sign in",
                "Starts the dock at sign-in and starts it again if it crashes. Only your account.",
                self.start_at_sign_in,
            ),
            (
                Toggle::ReplaceTaskbar,
                "Replace the Windows taskbar",
                "Hide the stock taskbar while the dock runs. Off: the dock sits above it.",
                s.replace_taskbar,
            ),
            (
                Toggle::Tooltips,
                "Tooltips",
                "Show the app name above the dock icon under the cursor.",
                s.tooltips,
            ),
            (
                Toggle::Previews,
                "Window previews",
                "Rest the cursor on an app to see live previews of its windows.",
                s.previews,
            ),
            (
                Toggle::PcInfo,
                "PC info",
                "CPU, RAM and GPU load in the dock, updated every 2 seconds.",
                s.pc_info,
            ),
            (
                Toggle::WinKey,
                "Windows key opens the launcher",
                "Press Windows alone for CrowShell's launcher; Win+ shortcuts still work.",
                s.win_key,
            ),
            (
                Toggle::AllDisplays,
                "Dock on every display",
                "A dock at the bottom of each monitor; the main one on the display chosen above.",
                s.all_displays,
            ),
            (
                Toggle::WithoutExplorer,
                "Run without Explorer",
                "Closes Windows' taskbar and desktop after sign-in; CrowShell is all there is.",
                s.without_explorer,
            ),
        ]
    }

    fn switch_rect(row: Rect) -> Rect {
        Rect::new(
            row.right() - 16.0 - 44.0,
            row.y + (ROW_H - 22.0) / 2.0,
            44.0,
            22.0,
        )
    }

    fn nav_rows(&self) -> Vec<Rect> {
        (0..SECTIONS.len())
            .map(|i| {
                Rect::new(
                    10.0,
                    NAV_Y + i as f32 * NAV_ROW - self.nav_scroll,
                    SIDEBAR_W - 20.0,
                    NAV_ROW - 4.0,
                )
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
                .position(|r| r.contains(x, y))
                .map(Hit::Nav);
        }
        if let Some((_, p)) = &self.page {
            if !self.page_area(size).contains(x, y) {
                return None;
            }
            return p.hit(self.scrolled_area(size), x, y).map(Hit::Page);
        }
        match self.section {
            _ if !self.page_area(size).contains(x, y)
                && matches!(
                    self.section,
                    SEC_SYSTEM
                        | SEC_DISPLAY
                        | SEC_SOUND
                        | SEC_INPUT
                        | SEC_STORAGE
                        | SEC_BLUETOOTH
                        | SEC_WIFI
                        | SEC_DEFAULTS
                        | SEC_UPDATE
                        | SEC_TIME
                        | SEC_ACCESS
                        | SEC_NETWORK
                        | SEC_POWER
                        | SEC_PERSONAL
                ) =>
            {
                None
            }
            SEC_SYSTEM => self
                .system
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::System),
            SEC_SOUND => self
                .sound
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Sound),
            SEC_NETWORK => self
                .network
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Net),
            SEC_POWER => self
                .power
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Power),
            SEC_PERSONAL => self
                .personal
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Personal),
            SEC_DEFAULTS => self
                .defaults
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Defaults),
            SEC_UPDATE => self
                .update
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Update),
            SEC_TIME => self
                .time
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Time),
            SEC_ACCESS => self
                .access
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Access),
            SEC_BLUETOOTH => self
                .bluetooth
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Bluetooth),
            SEC_WIFI => self
                .wifi
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Wifi),
            SEC_STORAGE => self
                .storage
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Storage),
            SEC_INPUT => self
                .input
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), x, y))
                .map(Hit::Input),
            SEC_DISPLAY => self
                .display
                .as_ref()
                .and_then(|p| p.hit(self.scrolled_area(size), self.page_area(size), x, y))
                .map(Hit::Screen),
            SEC_APPS => self.apps.as_ref().and_then(|a| {
                a.table
                    .hit(self.page_area(size), self.apps_pane().as_ref(), x, y)
                    .map(Hit::Table)
            }),
            SEC_DOCK => {
                if let Some((d, _)) = self
                    .display_pills(size)
                    .into_iter()
                    .find(|(_, r)| r.contains(x, y))
                {
                    return Some(Hit::Display(d));
                }
                self.toggles()
                    .iter()
                    .enumerate()
                    .find(|(i, _)| self.row(i + 1, size).contains(x, y))
                    .map(|(_, t)| Hit::Toggle(t.0))
            }
            SEC_LINKS => (0..LINKS.len())
                .find(|&i| self.link_rect(i, size).contains(x, y))
                .map(Hit::Link),
            _ => None,
        }
    }

    /// Windows settings shortcuts in two columns.
    fn link_rect(&self, i: usize, size: (f32, f32)) -> Rect {
        let full = self.row(0, size);
        let w = (full.w - 10.0) / 2.0;
        let (row, col) = (i / 2, i % 2);
        Rect::new(
            full.x + col as f32 * (w + 10.0),
            92.0 + row as f32 * (ROW_H + ROW_GAP),
            w,
            ROW_H,
        )
    }

    /// Applies a click: changes and saves the settings, then tells the dock.
    fn apply(&mut self, win: Win, hit: Hit) -> bool {
        // The dock and other pages save settings too.
        self.settings = Settings::load();
        self.finding = matches!(hit, Hit::Find | Hit::FindClear);
        match hit {
            Hit::Find => return true,
            Hit::FindClear => {
                self.set_find(String::new());
                return true;
            }
            Hit::Found(i) => {
                self.open_found(i);
                return true;
            }
            Hit::Page(h) => {
                if let Some((_, p)) = &mut self.page {
                    self.note = p.click(h, win);
                }
                let size = App::size(win);
                self.scroll_by(0.0, size);
                return true;
            }
            Hit::Nav(i) => {
                self.open_section(i);
                return true;
            }
            Hit::System(system::Hit::CopySpecs) => {
                if let Some(p) = &self.system {
                    match crow_win32::clipboard::set_text(win, &p.specs_text()) {
                        Ok(()) => self.copied = true,
                        Err(e) => self.note = Some((format!("Can't copy: {}", e.message()), true)),
                    }
                }
                return true;
            }
            Hit::Sound(sound_page::Hit::Link(i)) => {
                if let Err(e) = crow_win32::shell::open(sound_page::LINKS[i].1) {
                    self.note = Some((format!("Can't open it: {}", e.message()), true));
                }
                return true;
            }
            Hit::Sound(h) => {
                if let Some(p) = &mut self.sound {
                    self.note = p.apply(h).map(|m| (m, true));
                }
                return true;
            }
            Hit::Power(power_page::Hit::Link(i)) => {
                if let Err(e) = crow_win32::shell::open(power_page::LINKS[i].1) {
                    self.note = Some((format!("Can't open it: {}", e.message()), true));
                }
                return true;
            }
            Hit::Power(h) => {
                if let Some(p) = &mut self.power {
                    let (note, armed) = p.apply(h);
                    self.note = note;
                    if armed {
                        win.kill_timer(TIMER_DISARM);
                        win.set_timer(TIMER_DISARM, 4000);
                    }
                }
                return true;
            }
            Hit::Access(h) => {
                if let Some(p) = &mut self.access {
                    self.note = p.apply(h);
                }
                return true;
            }
            Hit::Time(h) => {
                if let Some(p) = &mut self.time {
                    self.note = p.apply(h);
                }
                return true;
            }
            Hit::Update(h) => {
                if let Some(p) = &mut self.update {
                    self.note = p.apply(h);
                }
                return true;
            }
            Hit::Defaults(h) => {
                if let Some(p) = &mut self.defaults {
                    self.note = p.apply(h);
                }
                return true;
            }
            Hit::Bluetooth(h) => {
                if let Some(p) = &mut self.bluetooth {
                    let (note, armed) = p.apply(h);
                    self.note = note;
                    if armed {
                        win.kill_timer(TIMER_DISARM);
                        win.set_timer(TIMER_DISARM, 4000);
                    }
                }
                return true;
            }
            Hit::Wifi(h) => {
                if let Some(p) = &mut self.wifi {
                    let (note, armed) = p.apply(h);
                    self.note = note;
                    if armed {
                        win.kill_timer(TIMER_DISARM);
                        win.set_timer(TIMER_DISARM, 4000);
                    }
                }
                return true;
            }
            Hit::Storage(h) => {
                if let Some(p) = &mut self.storage {
                    let (note, armed) = p.apply(h);
                    self.note = note;
                    if armed {
                        win.kill_timer(TIMER_DISARM);
                        win.set_timer(TIMER_DISARM, 4000);
                    }
                }
                return true;
            }
            Hit::Input(h) => {
                if let Some(p) = &mut self.input {
                    self.note = p.apply(h);
                }
                return true;
            }
            Hit::Screen(h) => {
                if let Some(p) = &mut self.display {
                    self.note = p.apply(h);
                    if p.counting() {
                        win.set_timer(TIMER_REVERT, 1000);
                    } else {
                        win.kill_timer(TIMER_REVERT);
                    }
                }
                return true;
            }
            Hit::Personal(personal_page::Hit::Link(i)) => {
                if let Err(e) = crow_win32::shell::open(personal_page::LINKS[i].1) {
                    self.note = Some((format!("Can't open it: {}", e.message()), true));
                }
                return true;
            }
            Hit::Personal(h) => {
                if let Some(p) = &mut self.personal {
                    self.note = p.apply(h, &self.renderer, win);
                }
                self.scroll_by(0.0, App::size(win));
                return true;
            }
            Hit::Net(network_page::Hit::Link(i)) => {
                if let Err(e) = crow_win32::shell::open(network_page::LINKS[i].1) {
                    self.note = Some((format!("Can't open it: {}", e.message()), true));
                }
                return true;
            }
            Hit::Net(network_page::Hit::Copy(i)) => {
                if let Some(text) = self.network.as_ref().and_then(|p| p.details(i)) {
                    match crow_win32::clipboard::set_text(win, &text) {
                        Ok(()) => self.net_copied = Some(i),
                        Err(e) => self.note = Some((format!("Can't copy: {}", e.message()), true)),
                    }
                }
                return true;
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
                    Some(Action::Uninstall(p)) => {
                        Some(match crow_win32::installed::uninstall(&p) {
                            Ok(()) => (format!("Started the uninstaller of {}", p.name), false),
                            Err(e) => {
                                (format!("Can't uninstall {}: {}", p.name, e.message()), true)
                            }
                        })
                    }
                    Some(Action::OpenLocation(l)) => open("the folder", &l),
                    Some(Action::OpenSettings) => open("Apps", "ms-settings:appsfeatures"),
                    None => None,
                };
                return true;
            }
            Hit::Table(h) => {
                if let Some(a) = &mut self.apps {
                    a.table.click(h);
                }
                self.note = None;
                return true;
            }
            Hit::Display(d) => self.settings.dock_display = d,
            Hit::Toggle(Toggle::StartAtSignIn) => {
                self.toggle_sign_in();
                return true;
            }
            Hit::Toggle(Toggle::ReplaceTaskbar) => {
                self.settings.replace_taskbar = !self.settings.replace_taskbar
            }
            Hit::Toggle(Toggle::Tooltips) => self.settings.tooltips = !self.settings.tooltips,
            Hit::Toggle(Toggle::Previews) => self.settings.previews = !self.settings.previews,
            Hit::Toggle(Toggle::PcInfo) => self.settings.pc_info = !self.settings.pc_info,
            Hit::Toggle(Toggle::WinKey) => self.settings.win_key = !self.settings.win_key,
            Hit::Toggle(Toggle::AllDisplays) => {
                self.settings.all_displays = !self.settings.all_displays
            }
            Hit::Toggle(Toggle::WithoutExplorer) => {
                self.settings.without_explorer = !self.settings.without_explorer;
            }
            Hit::Link(i) => {
                if let Err(e) = crow_win32::shell::open(LINKS[i].3) {
                    self.note = Some((format!("Can't open {}: {}", LINKS[i].1, e.message()), true));
                }
                return true;
            }
        }
        self.note = Some(match self.settings.save() {
            Ok(()) => match Hwnd::find_by_class(DOCK_CLASS) {
                Some(_) => {
                    tell_dock();
                    ("Saved. The dock has been updated.".into(), false)
                }
                None => (
                    "Saved. The dock will use it the next time it starts.".into(),
                    false,
                ),
            },
            Err(e) => (format!("Couldn't save the settings: {e}"), true),
        });
        true
    }

    /// Adds or removes this user's sign-in entry, which runs the dock's supervisor
    /// (`crowshell.exe --supervise`, next to this app).
    fn toggle_sign_in(&mut self) {
        let want = !self.start_at_sign_in;
        let dock = std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.parent()?.join("crowshell.exe")))
            .filter(|p| p.is_file());
        let r = match (want, dock) {
            (true, Some(d)) => crow_win32::startup::set_user_run(
                RUN_NAME,
                Some(&format!("\"{}\" --supervise", d.display())),
            ),
            (true, None) => {
                self.note = Some(("crowshell.exe is not next to Settings.".into(), true));
                return;
            }
            (false, _) => crow_win32::startup::set_user_run(RUN_NAME, None),
        };
        self.start_at_sign_in = crow_win32::startup::user_run(RUN_NAME).is_some();
        self.note = Some(match r {
            Ok(()) if self.start_at_sign_in => {
                ("CrowShell will start when you sign in.".into(), false)
            }
            Ok(()) => ("CrowShell will no longer start at sign-in.".into(), false),
            Err(e) => (
                format!("Couldn't change the sign-in entry: {}", e.message()),
                true,
            ),
        });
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
            c.text(&utf16("Find a setting"), &self.st.nav, room, MUTED);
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
            for (i, r) in self.nav_rows().into_iter().enumerate() {
                let active = i == self.section;
                if active {
                    c.fill_round_rect(r, 8.0, CARD_HOVER);
                    c.fill_round_rect(Rect::new(r.x, r.y + 10.0, 3.0, r.h - 20.0), 1.5, ACCENT);
                } else if self.hover == Some(Hit::Nav(i)) {
                    c.fill_round_rect(r, 8.0, CARD);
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
            SEC_SOUND => {
                if let Some(p) = &self.sound {
                    let hover = match self.hover {
                        Some(Hit::Sound(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| {
                        p.draw(c, area, hover, &self.icons)
                    });
                    if let (Some(e), None) = (&p.error, &self.note) {
                        c.text(
                            &utf16(e),
                            &self.st.row_sub,
                            Rect::new(x, h - 40.0, w - x - PAD, 30.0),
                            RED,
                        );
                    }
                }
            }
            SEC_POWER => {
                if let Some(p) = &self.power {
                    let hover = match self.hover {
                        Some(Hit::Power(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_PERSONAL => {
                if let Some(p) = &self.personal {
                    let hover = match self.hover {
                        Some(Hit::Personal(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_ACCESS => {
                if let Some(p) = &self.access {
                    let hover = match self.hover {
                        Some(Hit::Access(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_TIME => {
                if let Some(p) = &self.time {
                    let hover = match self.hover {
                        Some(Hit::Time(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_UPDATE => {
                if let Some(p) = &self.update {
                    let hover = match self.hover {
                        Some(Hit::Update(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_DEFAULTS => {
                if let Some(p) = &self.defaults {
                    let hover = match self.hover {
                        Some(Hit::Defaults(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| {
                        p.draw(c, area, hover, &self.icons)
                    });
                }
            }
            SEC_BLUETOOTH => {
                if let Some(p) = &self.bluetooth {
                    let hover = match self.hover {
                        Some(Hit::Bluetooth(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_WIFI => {
                if let Some(p) = &self.wifi {
                    let hover = match self.hover {
                        Some(Hit::Wifi(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| {
                        p.draw(c, &self.renderer, area, hover)
                    });
                }
            }
            SEC_STORAGE => {
                if let Some(p) = &self.storage {
                    let hover = match self.hover {
                        Some(Hit::Storage(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_INPUT => {
                if let Some(p) = &self.input {
                    let hover = match self.hover {
                        Some(Hit::Input(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| p.draw(c, area, hover));
                }
            }
            SEC_DISPLAY => {
                if let Some(p) = &self.display {
                    let hover = match self.hover {
                        Some(Hit::Screen(h)) => Some(h),
                        _ => None,
                    };
                    let (area, fixed) = (self.scrolled_area(size), self.page_area(size));
                    c.clip(fixed, |c| p.draw(c, area, fixed, hover));
                }
            }
            SEC_NETWORK => {
                if let Some(p) = &self.network {
                    let hover = match self.hover {
                        Some(Hit::Net(h)) => Some(h),
                        _ => None,
                    };
                    let area = self.scrolled_area(size);
                    c.clip(self.page_area(size), |c| {
                        p.draw(c, area, hover, self.net_copied)
                    });
                    if self.note.is_none() {
                        c.text(
                            &utf16(&p.summary()),
                            &self.st.row_sub,
                            Rect::new(x, h - 40.0, w - x - PAD, 30.0),
                            MUTED,
                        );
                    }
                }
            }
            SEC_APPS => {
                if let Some(a) = &self.apps {
                    self.draw_search(c, size);
                    let icon = |p: &str| self.icons.get(&p.to_lowercase()).and_then(|o| o.as_ref());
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
            SEC_DOCK => self.draw_dock(c, size),
            SEC_LINKS => self.draw_links(c, size),
            _ => self.draw_about(c, size),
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

    fn row_text(&self, c: &mut Canvas<'_>, r: Rect, title: &str, sub: &str, right: f32) {
        c.text(
            &utf16(title),
            &self.st.row_title,
            Rect::new(r.x + 18.0, r.y + 13.0, right - r.x - 30.0, 22.0),
            TEXT,
        );
        c.text(
            &utf16(sub),
            &self.st.row_sub,
            Rect::new(r.x + 18.0, r.y + 35.0, right - r.x - 30.0, 18.0),
            MUTED,
        );
    }

    fn draw_dock(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let r = self.row(0, size);
        c.fill_round_rect(r, 12.0, CARD);
        let pills = self.display_pills(size);
        let first_pill = pills.first().map_or(r.right(), |(_, p)| p.x);
        self.row_text(
            c,
            r,
            "Dock display",
            "Where the dock lives. Primary follows Windows.",
            first_pill,
        );
        let labels = self.display_options();
        for ((d, p), (_, label)) in pills.iter().zip(labels) {
            let on = self.settings.dock_display == *d;
            let bg = if on {
                ACCENT
            } else if self.hover == Some(Hit::Display(*d)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(*p, 8.0, bg);
            c.text(
                &utf16(&label),
                &self.st.pill,
                *p,
                if on { TEXT } else { MUTED },
            );
        }
        for (i, (t, title, sub, on)) in self.toggles().into_iter().enumerate() {
            let r = self.row(i + 1, size);
            let hover = self.hover == Some(Hit::Toggle(t));
            c.fill_round_rect(r, 12.0, if hover { CARD_HOVER } else { CARD });
            let sw = Self::switch_rect(r);
            self.row_text(c, r, title, sub, sw.x);
            c.fill_round_rect(
                sw,
                11.0,
                if on {
                    ACCENT
                } else {
                    Color::rgba(255, 255, 255, 0.16)
                },
            );
            let kx = if on { sw.right() - 11.0 } else { sw.x + 11.0 };
            c.fill_ellipse(kx, sw.y + 11.0, 8.0, 8.0, TEXT);
        }
    }

    fn draw_links(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        for (i, (glyph, title, sub, _)) in LINKS.iter().enumerate() {
            let r = self.link_rect(i, size);
            let hover = self.hover == Some(Hit::Link(i));
            c.fill_round_rect(r, 12.0, if hover { CARD_HOVER } else { CARD });
            let g = Rect::new(r.x + 14.0, r.y + (ROW_H - 36.0) / 2.0, 36.0, 36.0);
            c.fill_round_rect(g, 10.0, Color::rgba(10, 132, 255, 0.18));
            c.text(&utf16(&glyph.to_string()), &self.st.glyph_big, g, ACCENT);
            let tx = g.right() + 12.0;
            c.text(
                &utf16(title),
                &self.st.row_title,
                Rect::new(tx, r.y + 13.0, r.right() - tx - 34.0, 22.0),
                TEXT,
            );
            c.text(
                &utf16(sub),
                &self.st.row_sub,
                Rect::new(tx, r.y + 35.0, r.right() - tx - 34.0, 18.0),
                MUTED,
            );
            c.text(
                &utf16("\u{E8A7}"),
                &self.st.glyph,
                Rect::new(r.right() - 34.0, r.y, 24.0, r.h),
                FAINT,
            );
        }
    }

    fn draw_about(&self, c: &mut Canvas<'_>, size: (f32, f32)) {
        let r = self.row(0, size);
        let card = Rect::new(r.x, r.y, r.w, 200.0);
        c.fill_round_rect(card, 12.0, CARD);
        let lines = [
            format!("CrowShell {}", env!("CARGO_PKG_VERSION")),
            "A native Rust desktop for Windows 11: dock, launcher, Files, Tasks, Settings.".into(),
            "No web runtime: every surface is Win32 + Direct2D, drawn by CrowShell.".into(),
            format!(
                "Settings file: {}",
                Settings::path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "unavailable".into())
            ),
            format!(
                "Build: {}",
                if cfg!(debug_assertions) {
                    "debug"
                } else {
                    "release"
                }
            ),
        ];
        for (i, l) in lines.iter().enumerate() {
            let style = if i == 0 {
                &self.st.row_title
            } else {
                &self.st.body
            };
            c.text(
                &utf16(l),
                style,
                Rect::new(
                    card.x + 18.0,
                    card.y + 16.0 + i as f32 * 34.0,
                    card.w - 36.0,
                    26.0,
                ),
                if i == 0 { TEXT } else { MUTED },
            );
        }
    }
}

struct App {
    model: Model,
    surface: Option<Surface>,
    tracking: bool,
    /// The page is being dragged in (see [`page::Page::press`]).
    dragging: bool,
    caption: crow_ui::caption::Caption,
    /// The registered [`SHOW_SECTION`] message.
    show_section: u32,
}

impl App {
    fn size(win: Win) -> (f32, f32) {
        let (w, h) = win.client_size_px();
        let d = win.dpi();
        (dpi::to_dips(w as i32, d), dpi::to_dips(h as i32, d))
    }
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let App { caption, model, .. } = self;
        let control = |x, y| model.hit(Self::size(win), x, y).is_some();
        if let Some(r) = caption.on_message(win, &m, control) {
            return Some(r);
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
                self.model.win = Some(win);
                if let Some((_, p)) = &mut self.model.page {
                    p.window(win);
                }
                Some(0)
            }
            lighting_page::READY => {
                if let Some((_, p)) = &mut self.model.page {
                    p.poll();
                }
                win.invalidate();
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
                win.release_capture();
                if let Some((_, p)) = &mut self.model.page {
                    self.model.note = p.release();
                }
                let size = Self::size(win);
                self.model.scroll_by(0.0, size);
                win.invalidate();
                Some(0)
            }
            update_page::READY => {
                if let Some(p) = &mut self.model.update {
                    p.poll();
                }
                win.invalidate();
                Some(0)
            }
            defaults_page::READY => {
                if let Some(p) = &mut self.model.defaults {
                    p.refresh();
                }
                win.invalidate();
                Some(0)
            }
            bluetooth_page::READY => {
                if let Some(p) = &mut self.model.bluetooth
                    && let Some(note) = p.poll()
                {
                    self.model.note = Some(note);
                }
                win.invalidate();
                Some(0)
            }
            wifi_page::READY => {
                if let Some(p) = &mut self.model.wifi
                    && let Some(note) = p.poll()
                {
                    self.model.note = Some(note);
                }
                win.invalidate();
                Some(0)
            }
            storage_page::READY => {
                if let Some(p) = &mut self.model.storage
                    && let Some(note) = p.poll()
                {
                    self.model.note = Some(note);
                }
                win.invalidate();
                Some(0)
            }
            id if id == self.show_section && id != 0 => {
                if m.wparam < SECTIONS.len() {
                    self.model.open_section(m.wparam);
                    win.invalidate();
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
            WM_SIZE => {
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
            WM_DISPLAYCHANGE => {
                self.model.monitors = monitor::all();
                if let Some(p) = &mut self.model.display {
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
                // Dragging a sound slider (left button held).
                if m.wparam & 0x1 != 0
                    && let Some(Hit::Sound(h @ sound_page::Hit::Level(..))) = hit
                {
                    self.model.apply(win, Hit::Sound(h));
                    win.invalidate();
                }
                if m.wparam & 0x1 != 0
                    && let Some(Hit::Input(h @ input_page::Hit::Slider(..))) = hit
                    && let Some(p) = &mut self.model.input
                {
                    p.preview(h);
                    win.invalidate();
                }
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
                let (x, y) = m.point();
                let d = win.dpi();
                // A slider let go outside its row still applies the value shown.
                let dragged = self.model.input.as_ref().and_then(|p| p.dragged());
                if let Some(h) = dragged
                    && !matches!(
                        self.model
                            .hit(Self::size(win), dpi::to_dips(x, d), dpi::to_dips(y, d)),
                        Some(Hit::Input(input_page::Hit::Slider(..)))
                    )
                {
                    self.model.apply(win, Hit::Input(h));
                    win.invalidate();
                    return Some(0);
                }
                if let Some(hit) =
                    self.model
                        .hit(Self::size(win), dpi::to_dips(x, d), dpi::to_dips(y, d))
                {
                    if self.model.apply(win, hit) {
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
            WM_TIMER if m.wparam == TIMER_REVERT => {
                if let Some(p) = &mut self.model.display {
                    if let Some(note) = p.tick() {
                        self.model.note = Some(note);
                    }
                    if !p.counting() {
                        win.kill_timer(TIMER_REVERT);
                    }
                } else {
                    win.kill_timer(TIMER_REVERT);
                }
                win.invalidate();
                Some(0)
            }
            WM_TIMER if m.wparam == TIMER_DISARM => {
                win.kill_timer(TIMER_DISARM);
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
                        SEC_SOUND => {
                            if let Some(p) = &mut self.model.sound {
                                p.refresh();
                            }
                        }
                        SEC_NETWORK => {
                            if let Some(p) = &mut self.model.network {
                                p.refresh();
                            }
                        }
                        SEC_POWER => {
                            if let Some(p) = &mut self.model.power {
                                p.refresh();
                            }
                        }
                        SEC_PERSONAL => {
                            if let Some(p) = &mut self.model.personal {
                                p.refresh();
                            }
                        }
                        SEC_DISPLAY => {
                            if let Some(p) = &mut self.model.display {
                                p.refresh();
                            }
                        }
                        SEC_INPUT => {
                            if let Some(p) = &mut self.model.input {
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
                } else {
                    self.model.scroll_by(notches, size);
                }
                win.invalidate();
                Some(0)
            }
            personal_page::PICKED => {
                let Model {
                    personal, renderer, ..
                } = &mut self.model;
                if let Some(p) = personal {
                    p.picked(renderer);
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
            WM_KEYDOWN
                if self.model.section == SEC_WIFI
                    && self.model.wifi.as_ref().is_some_and(|p| p.typing()) =>
            {
                let k = m.vkey();
                if k != VK_RETURN.0 && k != VK_ESCAPE.0 {
                    return None;
                }
                if let Some(p) = &mut self.model.wifi {
                    let (note, _) = p.key(k == VK_RETURN.0);
                    if note.is_some() {
                        self.model.note = note;
                    }
                }
                win.invalidate();
                Some(0)
            }
            WM_CHAR
                if self.model.section == SEC_WIFI
                    && self.model.wifi.as_ref().is_some_and(|p| p.typing()) =>
            {
                let ch = m.wparam as u32;
                if ch == 0x16 {
                    // Ctrl+V
                    let text = crow_win32::clipboard::get_text(win).unwrap_or_default();
                    if let Some(p) = &mut self.model.wifi {
                        p.paste(text.trim_end_matches(['\r', '\n']));
                    }
                    win.invalidate();
                } else if let Some(p) = &mut self.model.wifi
                    && p.type_char(ch)
                {
                    win.invalidate();
                }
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
            WM_CHAR if self.model.page.is_some() => {
                let c = char::from_u32(m.wparam as u32);
                if let (Some(c), Some((_, p))) = (c, &mut self.model.page) {
                    if p.typed(c) {
                        if p.typing_scrolls_up() {
                            self.model.scroll = 0.0;
                        }
                    } else if !c.is_control() {
                        self.model.finding = true;
                        self.model.find_char(c);
                    }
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
                // Closing with a change still waiting counts as "Revert", as in Windows.
                win.kill_timer(TIMER_REVERT);
                if let Some(p) = &mut self.model.display
                    && p.counting()
                {
                    let _ = p.apply(display_page::Hit::Revert);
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
        [] => run(SEC_SYSTEM),
        [flag] if flag == crow_lighting::worker::ARGUMENT => crow_lighting::worker::run(),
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
        let n = d.lights.len();
        println!("{} ({:?}, {n} lights, {}) {}", d.name, d.kind, d.via, d.id);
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
    }
}

/// The registered message an open Settings window takes to switch to a section (`wparam`).
const SHOW_SECTION: &str = "CrowShell.Settings.ShowSection";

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
}

/// Tells the dock and the apps the settings file changed.
fn tell_dock() {
    crow_ui::glass::tell();
}

fn run(section: usize) -> crow_win32::Result<()> {
    // One Settings window: an open one switches to the page asked for and comes forward.
    let show_section = msg::register(SHOW_SECTION);
    if let Some(open) = Hwnd::find_by_class(CLASS) {
        open.post(show_section, section, 0);
        open.activate();
        return Ok(());
    }
    let class = WindowClass::register(CLASS)?;
    let opts = WindowOptions {
        title: "Settings".into(),
        kind: Default::default(),
        width_dips: 1180.0,
        height_dips: 760.0,
        no_redirection_bitmap: false,
    };
    let mut model = Model::new()?;
    if section != SEC_SYSTEM {
        model.open_section(section);
    }
    let app = App {
        caption: crow_ui::caption::Caption::new(&model.renderer, TITLE_H)?,
        model,
        surface: None,
        tracking: false,
        dragging: false,
        show_section,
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
        None => window.show(),
    }
    let code = msg::run_message_loop();
    drop(window);
    crow_win32::process::exit_now(code as u32)
}

/// Renders a section offscreen (CROWSHELL_SNAPSHOT_SECTION=0 to 9) for design review.
/// CROWSHELL_SNAPSHOT_DISPLAY_DEMO shows the Display page's countdown and rate list (nothing
/// is changed).
fn snapshot(path: &str) -> crow_win32::Result<()> {
    let mut m = Model::new()?;
    m.opaque = true;
    let section = std::env::var("CROWSHELL_SNAPSHOT_SECTION")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
        .min(SECTIONS.len() - 1);
    m.open_section(section);
    if let Some((_, p)) = &mut m.page {
        p.settle();
    }
    // CROWSHELL_SNAPSHOT_SCROLL: how far down the page, in DIPs.
    m.scroll = std::env::var("CROWSHELL_SNAPSHOT_SCROLL")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    // CROWSHELL_SNAPSHOT_WIFI_DEMO: the Wi-Fi page with made-up networks (nothing is read or
    // changed), a password being typed for the second one.
    if std::env::var_os("CROWSHELL_SNAPSHOT_WIFI_DEMO").is_some()
        && let Some(p) = &mut m.wifi
    {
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
    }
    if std::env::var_os("CROWSHELL_SNAPSHOT_DISPLAY_DEMO").is_some()
        && let Some(p) = &mut m.display
    {
        p.demo();
    }
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let size = (1180.0, 760.0);
    let area = m.page_area(size);
    if let Some(a) = &mut m.apps {
        a.table.step(3, area);
        a.table.hover = Some(table::Hit::Row(6));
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
        assert_eq!(section_by_name("nope"), None);
        assert_eq!(section_by_name(""), None);
    }
}
