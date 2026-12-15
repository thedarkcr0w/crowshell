//! CrowShell user settings (spec §2: per-user settings, separate from machine policy).
//!
//! Stored as `key = value` lines in `%LOCALAPPDATA%\CrowShell\settings.ini`, so they are easy to
//! read and to fix by hand. Unknown keys are kept when saving; bad values fall back to defaults
//! (and are reported by [`Settings::parse`]), never to a broken state.
//!
//! Apps notify the running shell after saving by posting the registered window message named
//! [`CHANGED_MESSAGE`] to the dock window, which then re-reads the file.

#![forbid(unsafe_code)]

pub mod colors;
mod file;
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
pub mod magnifier;
pub mod photos;
pub mod power;
pub mod saver;
pub mod snip;
pub mod trayapps;
pub mod update;
pub mod usbscreen;
pub mod zones;

use std::path::PathBuf;

/// The version of CrowShell, the one for all of its programs: the workspace's version in
/// `Cargo.toml` (`[workspace.package]`), which every crate takes. `scripts/make-release.ps1`
/// names the release after it, and the updater compares with it (`update`).
pub const CROWSHELL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Name of the registered window message that tells the shell the settings file changed.
pub const CHANGED_MESSAGE: &str = "CrowShell.SettingsChanged";
/// The registered message that has the dock forget what was copied.
pub const FORGET_COPIES_MESSAGE: &str = "CrowShell.ForgetCopies";

/// What [`Settings::web_page`] is until the user wants another.
const WEB_PAGE: &str = "https://www.google.com/search?q=%s";

/// Which display the dock lives on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DockDisplay {
    /// The primary display (Windows' choice).
    #[default]
    Primary,
    /// The display with the most pixels.
    Largest,
    /// The n-th display in Windows' enumeration order (0-based).
    Index(usize),
}

/// When Night light turns on and off by itself, in minutes after midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NightSchedule(pub (u16, u16));

impl NightSchedule {
    /// "21:00-07:00".
    pub fn parse(v: &str) -> Option<Self> {
        let time = |t: &str| {
            let (h, m) = t.trim().split_once(':')?;
            let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
            (h < 24 && m < 60).then(|| h * 60 + m)
        };
        let (from, to) = v.split_once('-')?;
        Some(Self((time(from)?, time(to)?)))
    }

    /// Whether a minute of the day is among them.
    pub fn contains(self, minute: u16) -> bool {
        let (from, to) = self.0;
        match from <= to {
            true => (from..to).contains(&minute),
            false => minute >= from || minute < to,
        }
    }

    /// "21:00-07:00".
    pub fn to_text(self) -> String {
        let (f, t) = self.0;
        format!("{:02}:{:02}-{:02}:{:02}", f / 60, f % 60, t / 60, t % 60)
    }
}

/// How the user calibrated a display's colors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenColors {
    /// The display's name that stays the same.
    pub display: String,
    /// Percent: 100 is as it is, for each but the brightness, which 0 leaves.
    pub gamma: u8,
    pub brightness: i8,
    pub contrast: u8,
    /// Red, green, blue.
    pub gains: [u8; 3],
}

impl ScreenColors {
    pub const GAMMA: std::ops::RangeInclusive<u8> = 60..=160;
    pub const BRIGHTNESS: std::ops::RangeInclusive<i8> = -20..=20;
    pub const CONTRAST: std::ops::RangeInclusive<u8> = 70..=130;
    pub const GAIN: std::ops::RangeInclusive<u8> = 60..=100;

    /// As the display is by itself.
    pub fn of(display: &str) -> Self {
        Self {
            display: display.into(),
            gamma: 100,
            brightness: 0,
            contrast: 100,
            gains: [100; 3],
        }
    }

    pub fn plain(&self) -> bool {
        *self == Self::of(&self.display)
    }

    /// "name|100|0|100|100|100|100".
    fn parse(v: &str) -> Option<Self> {
        let mut it = v.split('|').map(str::trim);
        let display = it.next().filter(|n| !n.is_empty())?.to_string();
        let mut n = || it.next()?.parse::<i16>().ok();
        let c = Self {
            display,
            gamma: u8::try_from(n()?).ok()?,
            brightness: i8::try_from(n()?).ok()?,
            contrast: u8::try_from(n()?).ok()?,
            gains: [
                u8::try_from(n()?).ok()?,
                u8::try_from(n()?).ok()?,
                u8::try_from(n()?).ok()?,
            ],
        };
        let fits = Self::GAMMA.contains(&c.gamma)
            && Self::BRIGHTNESS.contains(&c.brightness)
            && Self::CONTRAST.contains(&c.contrast)
            && c.gains.iter().all(|g| Self::GAIN.contains(g));
        fits.then_some(c)
    }

    fn to_text(&self) -> String {
        let [r, g, b] = self.gains;
        let Self {
            display,
            gamma,
            brightness,
            contrast,
            ..
        } = self;
        format!("{display}|{gamma}|{brightness}|{contrast}|{r}|{g}|{b}")
    }
}

/// What Aero-glass does to what is behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GlassEffect {
    Clear,
    #[default]
    Blurry,
    Frosted,
}

impl GlassEffect {
    const ALL: [(Self, &'static str); 3] = [
        (Self::Clear, "clear"),
        (Self::Blurry, "blurry"),
        (Self::Frosted, "frosted"),
    ];
}

/// A setting that is one of a few names.
macro_rules! named {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $v:ident = $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
        pub enum $name {
            $($(#[$vdoc])* $v),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$v),+];

            fn parse(v: &str) -> Option<Self> {
                match v {
                    $($text => Some(Self::$v),)+
                    _ => None,
                }
            }

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$v => $text),+
                }
            }
        }
    };
}

pub mod bar; // after the macro it uses
pub mod terminal;

named! {
    /// The edge of the screen the dock is on.
    Edge {
        #[default]
        Bottom = "bottom",
        Top = "top",
        Left = "left",
        Right = "right",
    }
}

impl Edge {
    /// On the left or right: the dock stands upright.
    pub fn upright(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }
}

named! {
    /// Whether the dock is a pill floating near the edge, or a bar along all of it.
    DockStyle {
        #[default]
        Floating = "floating",
        Bar = "bar",
    }
}

named! {
    /// Where the dock (or, on a bar, its apps) begins.
    DockAlign {
        #[default]
        Center = "center",
        /// On the left, or at the top where the dock stands upright.
        Start = "start",
    }
}

named! {
    DockSize {
        Small = "small",
        #[default]
        Medium = "medium",
        Large = "large",
    }
}

impl DockSize {
    /// How much larger than normal everything on the dock is.
    pub fn scale(self) -> f32 {
        match self {
            DockSize::Small => 0.8,
            DockSize::Medium => 1.0,
            DockSize::Large => 1.25,
        }
    }
}

named! {
    /// Whether the windows of an app share one button on the dock.
    Combine {
        #[default]
        Always = "always",
        /// Only where there is no room for all of them.
        WhenFull = "when_full",
        Never = "never",
    }
}

named! {
    /// What happens when a drive, a card, a disc or a phone is put in.
    PlugIn {
        Nothing = "nothing",
        /// A banner, which a click on opens it.
        #[default]
        Ask = "ask",
        /// It opens in Files.
        Open = "open",
        /// Its pictures are copied.
        Import = "import",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub dock_display: DockDisplay,
    /// Hide the stock taskbar while the dock runs (compatibility mode).
    pub replace_taskbar: bool,
    pub tooltips: bool,
    pub previews: bool,
    /// CPU, RAM and GPU load in the dock (samples every 2 seconds).
    pub pc_info: bool,
    /// Host the notification area so tray icons show with their own menus (ADR-0004). On by
    /// default; `false` is an escape hatch if a Windows update breaks it.
    pub tray_host: bool,
    /// The Windows key opens CrowShell's launcher instead of Windows' Start.
    pub win_key: bool,
    /// A dock on every display (the main one on `dock_display`).
    pub all_displays: bool,
    /// CrowShell draws the desktop (wallpaper and icons, `crowshell-files --desktop`) on the
    /// main display. Off by default: Explorer's desktop is shown.
    pub desktop: bool,
    /// Close Explorer when the dock starts: CrowShell is the whole shell.
    pub without_explorer: bool,
    /// Show CrowShell's notification banners also while Explorer runs (which shows Windows').
    pub banners: bool,
    /// Night light (warmer colors) is on now.
    pub night_on: bool,
    /// How warm, 1 to 100.
    pub night_warmth: u8,
    /// The hours Night light turns itself on for.
    pub night_schedule: Option<NightSchedule>,
    /// The displays whose colors are corrected.
    pub screen_colors: Vec<ScreenColors>,
    /// The hours "Do not disturb" turns itself on for.
    pub quiet_schedule: Option<NightSchedule>,
    /// "Do not disturb" also while an app fills the screen.
    pub quiet_fullscreen: bool,
    /// A banner when the battery of a mouse, keyboard or headset gets empty.
    pub battery_banners: bool,
    /// Say once a day when a drive is almost full.
    pub space_banners: bool,
    /// Folders that other programs show in Explorer's windows open in Files instead, while
    /// Explorer is not the shell.
    pub folder_windows: bool,
    /// Apps that show banners even then.
    pub loud_apps: Vec<String>,
    /// Apps whose banners make no sound.
    pub silent_apps: Vec<String>,
    /// Where wallpapers are picked from; empty: Windows' own.
    pub wallpaper_folders: Vec<String>,
    /// Change the wallpaper by itself every so many seconds.
    pub wallpaper_rotate: bool,
    pub wallpaper_seconds: u32,
    /// In no order.
    pub wallpaper_shuffle: bool,
    /// See-through windows, dock and panels, as Windows 7's Aero. Off by default.
    pub aero_glass: bool,
    pub glass_effect: GlassEffect,
    /// How solid the tint of the dock and the panels is, in percent.
    pub glass_tint: u8,
    /// The same for app windows.
    pub glass_window_tint: u8,
    /// The light on the glass, and the grain of frosted glass: 50 is normal.
    pub glass_shine: u8,
    pub glass_grain: u8,
    /// The tint's color; `None` is the effect's own.
    pub glass_color: Option<(u8, u8, u8)>,
    /// Do not disturb: no notification banners.
    pub quiet: bool,
    /// The same until then, in seconds since 1970 (a focus session of Clock's).
    pub quiet_until: u64,
    /// Apps (their AppUserModelIDs) that show no banners.
    pub quiet_apps: Vec<String>,
    /// Files lists hidden and system items (dimmed), as Explorer's "Hidden items".
    pub files_show_hidden: bool,
    /// Icons are shown on the desktop, and whether they stay lined up.
    pub desktop_icons: bool,
    pub desktop_auto_arrange: bool,
    /// The page Tasks opens on: one of [`TASKS_PAGES`].
    pub tasks_start_page: String,
    /// How often Tasks refreshes, in milliseconds: 500, 1000 or 4000; 0 is paused.
    pub tasks_update_ms: u32,
    /// The columns of Tasks' Details page, parted by commas; empty is the usual ones.
    pub tasks_details_columns: String,
    /// The microphone Recorder records, as Windows calls it; empty is the default one.
    pub recorder_microphone: String,
    /// How Tasks' pages were sorted last ("processes:memory:down, services:1:up").
    pub tasks_sort: String,
    /// Resting on a window's preview shows that window in its place, and at the dock's end
    /// the desktop, with glass outlines of the others.
    pub peek: bool,
    /// The strip at the dock's end that shows the desktop is always drawn, not only under the
    /// pointer.
    pub show_desktop: bool,
    /// Shaking a window by its title bar minimizes the others.
    pub shake: bool,
    /// Win+Tab opens Flip 3D instead of Task View (Win+Shift+Tab always opens it).
    pub flip3d: bool,
    pub dock_edge: Edge,
    pub dock_style: DockStyle,
    pub dock_align: DockAlign,
    pub dock_size: DockSize,
    /// The dock hides until the pointer comes to its edge.
    pub autohide: bool,
    /// What apps put on their taskbar button (progress, a badge, buttons in the preview)
    /// shows on the dock, where Explorer is not there to show it.
    pub marks: bool,
    /// Apps that want attention flash on the dock. Without Explorer it takes a function
    /// Microsoft does not document, so it is off.
    pub flash: bool,
    /// A dock that hides comes out for them.
    pub flash_shows: bool,
    /// Programs (their file names in lower case) whose icon in the notification area always
    /// stands on the dock.
    pub tray_apps: Vec<String>,
    /// The keyboard's language is on the dock, where there is more than one.
    pub language: bool,
    /// The tiles of quick settings in their order; empty: the usual ones.
    pub quick_tiles: Vec<String>,
    /// Window titles beside the icons.
    pub labels: bool,
    pub combine: Combine,
    /// The start menu in two columns instead of the launcher.
    pub classic_start: bool,
    /// Start lists the apps of Windows' that CrowShell has its own of, also without Explorer.
    pub windows_apps: bool,
    /// Win+R opens CrowShell's Run window instead of the launcher.
    pub run_box: bool,
    /// The launcher offers to search the web (off until it is wanted),
    pub web: bool,
    /// with this page, `%s` being what was typed.
    pub web_page: String,
    /// The clock shows seconds.
    pub seconds: bool,
    /// The calendar shows the numbers of the weeks.
    pub weeks: bool,
    /// Clocks of other places in the clock's tooltip: a name and Windows' time zone id.
    pub zones: Vec<(String, String)>,
    /// Keys and mouse for windows of other apps: always on top (Win+Ctrl+T), roll up
    /// (Win+Ctrl+R), transparency (Ctrl+Alt and the wheel over a title bar).
    pub window_extras: bool,
    /// Several desktops of windows (Win+Ctrl+D), where Explorer is not there for its own.
    pub desktops: bool,
    /// The dock, and Alt+Tab, show the windows of all desktops.
    pub desktops_in_dock: bool,
    pub desktops_in_switcher: bool,
    /// Programs (their paths) whose windows are on every desktop.
    pub desktops_everywhere: Vec<String>,
    /// Win+arrows and dragging to an edge put windows into halves and quarters, without
    /// Explorer;
    pub snap: bool,
    /// dragging does,
    pub snap_drag: bool,
    /// Win+Z shows layouts to choose from,
    pub snap_layouts: bool,
    /// and they come down while a window is dragged near the top.
    pub snap_bar: bool,
    /// Then the other windows are offered for the rest of the display.
    pub snap_assist: bool,
    /// Win+Up and Win+Down make quarters of halves.
    pub snap_quarters: bool,
    /// A window beside one that is resized gives way, or follows.
    pub snap_resize: bool,
    /// Windows that were put beside each other come to the front together.
    pub snap_groups: bool,
    /// Dragging with Shift puts windows into the places the user drew ([`zones`]).
    pub snap_zones: bool,
    /// Windows go back to a display that is there again.
    pub remember_places: bool,
    /// The dock plays Windows' sign-in sound once CrowShell has started at sign-in.
    pub sound_sign_in: bool,
    /// Notification banners of the dock's play Windows' notification sound.
    pub sound_notify: bool,
    /// Print Screen opens CrowShell's screenshot tool; otherwise it is Windows' (the whole
    /// screen to the clipboard).
    pub print_screen: bool,
    /// The Windows keys do nothing while a fullscreen game is in front (`keys.win_off_in_games`).
    pub win_off_in_games: bool,
    /// Win+Shift+C picks a color from the screen.
    pub color_picker: bool,
    /// Power plans that are used by themselves.
    pub power: power::Rules,
    /// The dock remembers what was copied (Win+V), and so many things at most besides the
    /// pinned ones.
    pub clip_history: bool,
    pub clip_most: u32,
    /// The menu of an app on the dock can end it, too.
    pub end_task: bool,
    /// After a screenshot a card with the picture shows in the corner; otherwise only a word.
    pub shot_card: bool,
    /// Films of the screen have what the PC plays, and the microphone, in them.
    pub film_sound: bool,
    pub film_microphone: bool,
    /// Startup apps that the dock starts (without Explorer) wait so many seconds.
    pub startup_delay: u32,
    /// The color of what is chosen, switched on or to be clicked; `None` is CrowShell's blue.
    pub accent: Option<(u8, u8, u8)>,
    /// The theme used last; empty for none.
    pub theme: String,
    /// What a theme changes besides colors and the wallpaper.
    pub theme_sounds: bool,
    pub theme_saver: bool,
    pub theme_pointers: bool,
    /// Something happens when a drive is put in, and what, for each kind of it.
    pub autoplay: bool,
    pub autoplay_usb: PlugIn,
    pub autoplay_card: PlugIn,
    pub autoplay_disc: PlugIn,
    pub autoplay_phone: PlugIn,
    /// What is on the dock beside the apps.
    pub bar: bar::Bar,
    /// Lines this version does not understand, kept verbatim when saving.
    extra: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            dock_display: DockDisplay::Primary,
            replace_taskbar: true,
            tooltips: true,
            previews: true,
            pc_info: true,
            tray_host: true,
            win_key: true,
            all_displays: true,
            desktop: false,
            without_explorer: false,
            banners: false,
            night_on: false,
            night_warmth: 50,
            night_schedule: None,
            screen_colors: Vec::new(),
            quiet_schedule: None,
            quiet_fullscreen: true,
            battery_banners: true,
            space_banners: true,
            folder_windows: true,
            loud_apps: Vec::new(),
            silent_apps: Vec::new(),
            wallpaper_folders: Vec::new(),
            wallpaper_rotate: false,
            wallpaper_seconds: 600,
            wallpaper_shuffle: false,
            aero_glass: false,
            glass_effect: GlassEffect::Blurry,
            glass_tint: 50,
            glass_window_tint: 50,
            glass_shine: 50,
            glass_grain: 50,
            glass_color: None,
            quiet: false,
            quiet_until: 0,
            quiet_apps: Vec::new(),
            files_show_hidden: false,
            desktop_icons: true,
            desktop_auto_arrange: false,
            tasks_start_page: "processes".into(),
            tasks_update_ms: 1000,
            tasks_details_columns: String::new(),
            recorder_microphone: String::new(),
            tasks_sort: String::new(),
            peek: true,
            show_desktop: false,
            shake: true,
            flip3d: false,
            dock_edge: Edge::default(),
            dock_style: DockStyle::default(),
            dock_align: DockAlign::default(),
            dock_size: DockSize::default(),
            autohide: false,
            marks: true,
            flash: false,
            flash_shows: false,
            tray_apps: Vec::new(),
            language: true,
            quick_tiles: Vec::new(),
            labels: false,
            combine: Combine::default(),
            classic_start: false,
            windows_apps: false,
            run_box: true,
            seconds: false,
            weeks: false,
            zones: Vec::new(),
            window_extras: false,
            desktops: true,
            desktops_in_dock: false,
            desktops_in_switcher: false,
            desktops_everywhere: Vec::new(),
            snap: true,
            snap_drag: true,
            snap_layouts: true,
            snap_bar: false,
            snap_assist: false,
            snap_quarters: false,
            snap_resize: false,
            snap_groups: false,
            snap_zones: true,
            remember_places: false,
            sound_sign_in: false,
            sound_notify: true,
            print_screen: true,
            win_off_in_games: false,
            color_picker: true,
            power: power::Rules::default(),
            clip_history: true,
            clip_most: 30,
            end_task: false,
            shot_card: true,
            film_sound: true,
            film_microphone: false,
            startup_delay: 0,
            accent: None,
            theme: String::new(),
            web: false,
            web_page: WEB_PAGE.into(),
            theme_sounds: true,
            theme_saver: true,
            theme_pointers: true,
            autoplay: true,
            autoplay_usb: PlugIn::default(),
            autoplay_card: PlugIn::default(),
            autoplay_disc: PlugIn::default(),
            autoplay_phone: PlugIn::default(),
            bar: bar::Bar::default(),
            extra: Vec::new(),
        }
    }
}

/// The tiles quick settings can have: what the file calls them, and people.
pub const QUICK_TILES: [(&str, &str); 15] = [
    ("wifi", "Wi-Fi"),
    ("bluetooth", "Bluetooth"),
    ("night", "Night light"),
    ("focus", "Focus"),
    ("access", "Accessibility"),
    ("project", "Project"),
    ("snip", "Snip"),
    ("settings", "Settings"),
    ("files", "Files"),
    ("airplane", "Airplane mode"),
    ("hotspot", "Hotspot"),
    ("vpn", "VPN"),
    ("magnifier", "Magnifier"),
    ("colors", "Color filter"),
    ("keyboard", "Keyboard"),
];
/// The first ones are there unless the user chose others.
const QUICK_USUAL: usize = 9;

/// How often a wallpaper may change: every 3 seconds to once a week.
pub const WALLPAPER_SECONDS: std::ops::RangeInclusive<u32> = 3..=604_800;

/// Pages Tasks can open on (`tasks.start_page`).
pub const TASKS_PAGES: [&str; 8] = [
    "processes",
    "performance",
    "sensors",
    "app_history",
    "startup",
    "users",
    "details",
    "services",
];

fn parse_bool(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn percent(v: &str) -> Option<u8> {
    v.parse::<u8>().ok().filter(|n| *n <= 100)
}

/// "one; two".
fn ids(v: &str) -> Vec<String> {
    let ids = v.split(';').map(str::trim).filter(|a| !a.is_empty());
    ids.map(String::from).collect()
}

/// "#1A2B3C", with or without the "#".
pub fn parse_color(v: &str) -> Option<(u8, u8, u8)> {
    let v = v.trim().trim_start_matches('#');
    let n = u32::from_str_radix(v, 16).ok().filter(|_| v.len() == 6)?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

impl Settings {
    /// Parses settings text. Returns the settings and a list of problems (bad lines), each of
    /// which left the default in place.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut s = Self::default();
        let mut problems = Vec::new();
        for raw in text.trim_start_matches('\u{FEFF}').lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                problems.push(format!("not a key = value line: {line}"));
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            let ok = match k {
                "dock.display" => match v {
                    "primary" => Some(DockDisplay::Primary),
                    "largest" => Some(DockDisplay::Largest),
                    n => n.parse().ok().map(DockDisplay::Index),
                }
                .map(|d| s.dock_display = d)
                .is_some(),
                "dock.replace_taskbar" => parse_bool(v).map(|b| s.replace_taskbar = b).is_some(),
                "dock.tooltips" => parse_bool(v).map(|b| s.tooltips = b).is_some(),
                "dock.previews" => parse_bool(v).map(|b| s.previews = b).is_some(),
                "dock.pc_info" => parse_bool(v).map(|b| s.pc_info = b).is_some(),
                "dock.tray_host" => parse_bool(v).map(|b| s.tray_host = b).is_some(),
                "dock.win_key" => parse_bool(v).map(|b| s.win_key = b).is_some(),
                "dock.all_displays" => parse_bool(v).map(|b| s.all_displays = b).is_some(),
                "dock.desktop" => parse_bool(v).map(|b| s.desktop = b).is_some(),
                "dock.without_explorer" => parse_bool(v).map(|b| s.without_explorer = b).is_some(),
                "dock.banners" => parse_bool(v).map(|b| s.banners = b).is_some(),
                "night.on" => parse_bool(v).map(|b| s.night_on = b).is_some(),
                "night.warmth" => v
                    .parse::<u8>()
                    .ok()
                    .filter(|n| (1..=100).contains(n))
                    .map(|n| s.night_warmth = n)
                    .is_some(),
                "night.schedule" if v == "never" => {
                    s.night_schedule = None;
                    true
                }
                "night.schedule" => NightSchedule::parse(v)
                    .map(|n| s.night_schedule = Some(n))
                    .is_some(),
                "wallpaper.folders" => {
                    // No Windows path has a "|" in it.
                    s.wallpaper_folders = v
                        .split('|')
                        .map(|f| f.trim().to_string())
                        .filter(|f| !f.is_empty())
                        .collect();
                    true
                }
                "wallpaper.rotate" => parse_bool(v).map(|b| s.wallpaper_rotate = b).is_some(),
                "wallpaper.seconds" => v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| WALLPAPER_SECONDS.contains(n))
                    .map(|n| s.wallpaper_seconds = n)
                    .is_some(),
                "wallpaper.shuffle" => parse_bool(v).map(|b| s.wallpaper_shuffle = b).is_some(),
                "glass.on" => parse_bool(v).map(|b| s.aero_glass = b).is_some(),
                "glass.effect" => GlassEffect::ALL
                    .iter()
                    .find(|(_, n)| *n == v)
                    .map(|(e, _)| s.glass_effect = *e)
                    .is_some(),
                "glass.tint" => percent(v).map(|n| s.glass_tint = n).is_some(),
                "glass.window_tint" => percent(v).map(|n| s.glass_window_tint = n).is_some(),
                "glass.shine" => percent(v).map(|n| s.glass_shine = n).is_some(),
                "glass.grain" => percent(v).map(|n| s.glass_grain = n).is_some(),
                "glass.color" if v == "default" => {
                    s.glass_color = None;
                    true
                }
                "glass.color" => parse_color(v).map(|c| s.glass_color = Some(c)).is_some(),
                "notify.quiet_until" => v.parse().map(|n| s.quiet_until = n).is_ok(),
                "notify.quiet" => parse_bool(v).map(|b| s.quiet = b).is_some(),
                "notify.quiet_apps" => {
                    s.quiet_apps = ids(v);
                    true
                }
                "notify.quiet_hours" if v == "never" => {
                    s.quiet_schedule = None;
                    true
                }
                "notify.quiet_hours" => NightSchedule::parse(v)
                    .map(|n| s.quiet_schedule = Some(n))
                    .is_some(),
                "notify.quiet_fullscreen" => {
                    parse_bool(v).map(|b| s.quiet_fullscreen = b).is_some()
                }
                "notify.space" => parse_bool(v).map(|b| s.space_banners = b).is_some(),
                "dock.folder_windows" => parse_bool(v).map(|b| s.folder_windows = b).is_some(),
                "notify.batteries" => parse_bool(v).map(|b| s.battery_banners = b).is_some(),
                "notify.loud_apps" => {
                    s.loud_apps = ids(v);
                    true
                }
                "notify.silent_apps" => {
                    s.silent_apps = ids(v);
                    true
                }
                "display.colors" => {
                    let all = v.split(';').map(str::trim).filter(|c| !c.is_empty());
                    s.screen_colors = all.filter_map(ScreenColors::parse).collect();
                    true
                }
                "files.show_hidden" => parse_bool(v).map(|b| s.files_show_hidden = b).is_some(),
                "desktop.icons" => parse_bool(v).map(|b| s.desktop_icons = b).is_some(),
                "desktop.auto_arrange" => {
                    parse_bool(v).map(|b| s.desktop_auto_arrange = b).is_some()
                }
                "tasks.start_page" => TASKS_PAGES
                    .contains(&v)
                    .then(|| s.tasks_start_page = v.to_string())
                    .is_some(),
                "tasks.update_ms" => v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| [0, 500, 1000, 4000].contains(n))
                    .map(|n| s.tasks_update_ms = n)
                    .is_some(),
                "dock.peek" => parse_bool(v).map(|b| s.peek = b).is_some(),
                "dock.show_desktop" => parse_bool(v).map(|b| s.show_desktop = b).is_some(),
                "dock.flip3d" => parse_bool(v).map(|b| s.flip3d = b).is_some(),
                "dock.edge" => Edge::parse(v).map(|x| s.dock_edge = x).is_some(),
                "dock.style" => DockStyle::parse(v).map(|x| s.dock_style = x).is_some(),
                "dock.align" => DockAlign::parse(v).map(|x| s.dock_align = x).is_some(),
                "dock.size" => DockSize::parse(v).map(|x| s.dock_size = x).is_some(),
                "dock.autohide" => parse_bool(v).map(|b| s.autohide = b).is_some(),
                "dock.marks" => parse_bool(v).map(|b| s.marks = b).is_some(),
                "dock.flash" => parse_bool(v).map(|b| s.flash = b).is_some(),
                "dock.flash_shows" => parse_bool(v).map(|b| s.flash_shows = b).is_some(),
                "dock.tray_apps" => {
                    s.tray_apps = ids(v);
                    true
                }
                "dock.language" => parse_bool(v).map(|b| s.language = b).is_some(),
                "quick.tiles" => {
                    s.quick_tiles = ids(v);
                    true
                }
                "dock.labels" => parse_bool(v).map(|b| s.labels = b).is_some(),
                "dock.combine" => Combine::parse(v).map(|x| s.combine = x).is_some(),
                "start.web" => parse_bool(v).map(|b| s.web = b).is_some(),
                "start.web_page" => {
                    let page = v.starts_with("https://") && v.contains("%s");
                    if page {
                        s.web_page = v.into();
                    }
                    page
                }
                "start.classic" => parse_bool(v).map(|b| s.classic_start = b).is_some(),
                "start.windows_apps" => parse_bool(v).map(|b| s.windows_apps = b).is_some(),
                "run.box" => parse_bool(v).map(|b| s.run_box = b).is_some(),
                "clock.seconds" => parse_bool(v).map(|b| s.seconds = b).is_some(),
                "clock.weeks" => parse_bool(v).map(|b| s.weeks = b).is_some(),
                "clock.zones" => {
                    let zones = v.split(';').filter_map(|z| z.split_once('|'));
                    s.zones = zones
                        .map(|(n, id)| (n.trim().to_string(), id.trim().to_string()))
                        .filter(|(_, id)| !id.is_empty())
                        .collect();
                    true
                }
                "windows.shake" => parse_bool(v).map(|b| s.shake = b).is_some(),
                "windows.extras" => parse_bool(v).map(|b| s.window_extras = b).is_some(),
                "desktops.on" => parse_bool(v).map(|b| s.desktops = b).is_some(),
                "desktops.in_dock" => parse_bool(v).map(|b| s.desktops_in_dock = b).is_some(),
                "desktops.in_switcher" => {
                    parse_bool(v).map(|b| s.desktops_in_switcher = b).is_some()
                }
                "windows.snap" => parse_bool(v).map(|b| s.snap = b).is_some(),
                "windows.snap_drag" => parse_bool(v).map(|b| s.snap_drag = b).is_some(),
                "windows.snap_layouts" => parse_bool(v).map(|b| s.snap_layouts = b).is_some(),
                "windows.snap_bar" => parse_bool(v).map(|b| s.snap_bar = b).is_some(),
                "windows.snap_assist" => parse_bool(v).map(|b| s.snap_assist = b).is_some(),
                "windows.snap_quarters" => parse_bool(v).map(|b| s.snap_quarters = b).is_some(),
                "windows.snap_resize" => parse_bool(v).map(|b| s.snap_resize = b).is_some(),
                "windows.snap_groups" => parse_bool(v).map(|b| s.snap_groups = b).is_some(),
                "windows.snap_zones" => parse_bool(v).map(|b| s.snap_zones = b).is_some(),
                "windows.remember_places" => parse_bool(v).map(|b| s.remember_places = b).is_some(),
                "desktops.everywhere" => {
                    // No Windows path has a "|" in it.
                    let all = v.split('|').map(str::trim).filter(|p| !p.is_empty());
                    s.desktops_everywhere = all.map(String::from).collect();
                    true
                }
                "recorder.microphone" => {
                    s.recorder_microphone = v.to_string();
                    true
                }
                "tasks.sort" => {
                    s.tasks_sort = v.to_string();
                    true
                }
                "tasks.details_columns" => {
                    s.tasks_details_columns = v.to_string();
                    true
                }
                "sound.sign_in" => parse_bool(v).map(|b| s.sound_sign_in = b).is_some(),
                "sound.notify" => parse_bool(v).map(|b| s.sound_notify = b).is_some(),
                "keys.print_screen" => parse_bool(v).map(|b| s.print_screen = b).is_some(),
                "keys.win_off_in_games" => parse_bool(v).map(|b| s.win_off_in_games = b).is_some(),
                "keys.color_picker" => parse_bool(v).map(|b| s.color_picker = b).is_some(),
                k if k.starts_with("power.") => {
                    let known = s.power.line(&k["power.".len()..], v);
                    if known.is_none() {
                        s.extra.push(raw.to_string());
                    }
                    known.unwrap_or(true)
                }
                "clip.history" => parse_bool(v).map(|b| s.clip_history = b).is_some(),
                "clip.most" => v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=200).contains(n))
                    .map(|n| s.clip_most = n)
                    .is_some(),
                "dock.end_task" => parse_bool(v).map(|b| s.end_task = b).is_some(),
                "snip.card" => parse_bool(v).map(|b| s.shot_card = b).is_some(),
                "snip.film_sound" => parse_bool(v).map(|b| s.film_sound = b).is_some(),
                "snip.film_microphone" => parse_bool(v).map(|b| s.film_microphone = b).is_some(),
                "accent" if v == "default" => {
                    s.accent = None;
                    true
                }
                "accent" => parse_color(v).map(|c| s.accent = Some(c)).is_some(),
                "theme" => {
                    s.theme = v.to_string();
                    true
                }
                "startup.delay" => v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n <= 600)
                    .map(|n| s.startup_delay = n)
                    .is_some(),
                "theme.change_sounds" => parse_bool(v).map(|b| s.theme_sounds = b).is_some(),
                "theme.change_saver" => parse_bool(v).map(|b| s.theme_saver = b).is_some(),
                "theme.change_pointers" => parse_bool(v).map(|b| s.theme_pointers = b).is_some(),
                "autoplay.on" => parse_bool(v).map(|b| s.autoplay = b).is_some(),
                "autoplay.usb" => PlugIn::parse(v).map(|x| s.autoplay_usb = x).is_some(),
                "autoplay.card" => PlugIn::parse(v).map(|x| s.autoplay_card = x).is_some(),
                "autoplay.disc" => PlugIn::parse(v).map(|x| s.autoplay_disc = x).is_some(),
                "autoplay.phone" => PlugIn::parse(v).map(|x| s.autoplay_phone = x).is_some(),
                _ => s.bar.set(k, v).unwrap_or_else(|| {
                    s.extra.push(raw.to_string());
                    true
                }),
            };
            if !ok {
                problems.push(format!("bad value for {k}: {v}"));
            }
        }
        (s, problems)
    }

    pub fn to_text(&self) -> String {
        let display = match self.dock_display {
            DockDisplay::Primary => "primary".to_string(),
            DockDisplay::Largest => "largest".to_string(),
            DockDisplay::Index(n) => n.to_string(),
        };
        let mut out = format!(
            "# CrowShell settings. Edit here or in CrowShell Settings.\n\
             dock.display = {display}\n\
             dock.replace_taskbar = {}\n\
             dock.tooltips = {}\n\
             dock.previews = {}\n\
             dock.pc_info = {}\n\
             dock.tray_host = {}\n\
             dock.win_key = {}\n\
             dock.all_displays = {}\n\
             dock.desktop = {}\n\
             dock.without_explorer = {}\n\
             dock.banners = {}\n\
             night.on = {}\n\
             night.warmth = {}\n\
             night.schedule = {}\n\
             wallpaper.folders = {}\n\
             wallpaper.rotate = {}\n\
             wallpaper.seconds = {}\n\
             wallpaper.shuffle = {}\n\
             glass.on = {}\n\
             glass.effect = {}\n\
             glass.tint = {}\n\
             glass.window_tint = {}\n\
             glass.shine = {}\n\
             glass.grain = {}\n\
             glass.color = {}\n\
             files.show_hidden = {}\n\
             tasks.start_page = {}\n\
             tasks.update_ms = {}\n",
            self.replace_taskbar,
            self.tooltips,
            self.previews,
            self.pc_info,
            self.tray_host,
            self.win_key,
            self.all_displays,
            self.desktop,
            self.without_explorer,
            self.banners,
            self.night_on,
            self.night_warmth,
            self.night_schedule
                .map_or("never".to_string(), NightSchedule::to_text),
            self.wallpaper_folders.join("|"),
            self.wallpaper_rotate,
            self.wallpaper_seconds,
            self.wallpaper_shuffle,
            self.aero_glass,
            GlassEffect::ALL
                .iter()
                .find(|(e, _)| *e == self.glass_effect)
                .map_or("", |(_, n)| n),
            self.glass_tint,
            self.glass_window_tint,
            self.glass_shine,
            self.glass_grain,
            self.glass_color
                .map_or("default".to_string(), |(r, g, b)| format!(
                    "#{r:02X}{g:02X}{b:02X}"
                )),
            self.files_show_hidden,
            self.tasks_start_page,
            self.tasks_update_ms
        );
        out.push_str(&format!("notify.quiet = {}\n", self.quiet));
        if self.quiet_until > 0 {
            out.push_str(&format!("notify.quiet_until = {}\n", self.quiet_until));
        }
        for (k, apps) in [
            ("notify.quiet_apps", &self.quiet_apps),
            ("notify.loud_apps", &self.loud_apps),
            ("notify.silent_apps", &self.silent_apps),
            ("dock.tray_apps", &self.tray_apps),
            ("quick.tiles", &self.quick_tiles),
        ] {
            if !apps.is_empty() {
                out.push_str(&format!("{k} = {}\n", apps.join("; ")));
            }
        }
        if !self.quiet_fullscreen {
            out.push_str("notify.quiet_fullscreen = false\n");
        }
        if !self.battery_banners {
            out.push_str("notify.batteries = false\n");
        }
        if !self.space_banners {
            out.push_str("notify.space = false\n");
        }
        if !self.folder_windows {
            out.push_str("dock.folder_windows = false\n");
        }
        if let Some(h) = self.quiet_schedule {
            out.push_str(&format!("notify.quiet_hours = {}\n", h.to_text()));
        }
        if !self.screen_colors.is_empty() {
            let all = self.screen_colors.iter().map(ScreenColors::to_text);
            let all: Vec<String> = all.collect();
            out.push_str(&format!("display.colors = {}\n", all.join("; ")));
        }
        if !self.recorder_microphone.is_empty() {
            out.push_str(&format!(
                "recorder.microphone = {}\n",
                self.recorder_microphone
            ));
        }
        if !self.tasks_sort.is_empty() {
            out.push_str(&format!("tasks.sort = {}\n", self.tasks_sort));
        }
        if !self.tasks_details_columns.is_empty() {
            out.push_str(&format!(
                "tasks.details_columns = {}\n",
                self.tasks_details_columns
            ));
        }
        for (k, v) in [
            ("dock.peek", self.peek),
            ("dock.show_desktop", self.show_desktop),
            ("dock.flip3d", self.flip3d),
            ("dock.autohide", self.autohide),
            ("dock.labels", self.labels),
            ("dock.marks", self.marks),
            ("dock.flash", self.flash),
            ("dock.flash_shows", self.flash_shows),
            ("dock.language", self.language),
            ("start.classic", self.classic_start),
            ("start.windows_apps", self.windows_apps),
            ("run.box", self.run_box),
            ("clock.seconds", self.seconds),
            ("clock.weeks", self.weeks),
            ("windows.shake", self.shake),
            ("windows.extras", self.window_extras),
            ("desktop.icons", self.desktop_icons),
            ("desktop.auto_arrange", self.desktop_auto_arrange),
            ("desktops.on", self.desktops),
            ("desktops.in_dock", self.desktops_in_dock),
            ("desktops.in_switcher", self.desktops_in_switcher),
            ("windows.snap", self.snap),
            ("windows.snap_drag", self.snap_drag),
            ("windows.snap_layouts", self.snap_layouts),
            ("windows.snap_bar", self.snap_bar),
            ("windows.snap_assist", self.snap_assist),
            ("windows.snap_quarters", self.snap_quarters),
            ("windows.snap_resize", self.snap_resize),
            ("windows.snap_groups", self.snap_groups),
            ("windows.snap_zones", self.snap_zones),
            ("windows.remember_places", self.remember_places),
        ] {
            out.push_str(&format!("{k} = {v}\n"));
        }
        for (k, v) in [
            ("dock.edge", self.dock_edge.name()),
            ("dock.style", self.dock_style.name()),
            ("dock.align", self.dock_align.name()),
            ("dock.size", self.dock_size.name()),
            ("dock.combine", self.combine.name()),
        ] {
            out.push_str(&format!("{k} = {v}\n"));
        }
        if !self.desktops_everywhere.is_empty() {
            let all = self.desktops_everywhere.join("|");
            out.push_str(&format!("desktops.everywhere = {all}\n"));
        }
        if !self.zones.is_empty() {
            let zones: Vec<String> = self.zones.iter().map(|(n, z)| format!("{n}|{z}")).collect();
            out.push_str(&format!("clock.zones = {}\n", zones.join("; ")));
        }
        out.push_str(&format!("sound.sign_in = {}\n", self.sound_sign_in));
        out.push_str(&format!("sound.notify = {}\n", self.sound_notify));
        out.push_str(&format!("keys.print_screen = {}\n", self.print_screen));
        if self.win_off_in_games {
            out.push_str("keys.win_off_in_games = true\n");
        }
        out.push_str(&format!("keys.color_picker = {}\n", self.color_picker));
        out.push_str(&self.power.to_text());
        out.push_str(&format!("clip.history = {}\n", self.clip_history));
        out.push_str(&format!("clip.most = {}\n", self.clip_most));
        out.push_str(&format!("dock.end_task = {}\n", self.end_task));
        out.push_str(&format!("start.web = {}\n", self.web));
        if self.web_page != WEB_PAGE {
            out.push_str(&format!("start.web_page = {}\n", self.web_page));
        }
        out.push_str(&format!("startup.delay = {}\n", self.startup_delay));
        let accent = self.accent.map_or("default".to_string(), |(r, g, b)| {
            format!("#{r:02X}{g:02X}{b:02X}")
        });
        out.push_str(&format!("accent = {accent}\n"));
        if !self.theme.is_empty() {
            out.push_str(&format!("theme = {}\n", self.theme));
        }
        out.push_str(&format!("theme.change_sounds = {}\n", self.theme_sounds));
        out.push_str(&format!("theme.change_saver = {}\n", self.theme_saver));
        out.push_str(&format!(
            "theme.change_pointers = {}\n",
            self.theme_pointers
        ));
        out.push_str(&format!("autoplay.on = {}\n", self.autoplay));
        for (k, v) in [
            ("usb", self.autoplay_usb),
            ("card", self.autoplay_card),
            ("disc", self.autoplay_disc),
            ("phone", self.autoplay_phone),
        ] {
            out.push_str(&format!("autoplay.{k} = {}\n", v.name()));
        }
        out.push_str(&self.bar.to_text());
        for l in &self.extra {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    /// The dock's clock shows seconds.
    pub fn shows_seconds(&self) -> bool {
        let asked = self.seconds || self.bar.clock_time.contains('s');
        asked && self.bar.cards.shows(bar::Card::Clock)
    }

    /// "Do not disturb" is on at this minute of the day.
    pub fn quiet_at(&self, minute: u16) -> bool {
        let hours = self.quiet_schedule.is_some_and(|h| h.contains(minute));
        self.quiet_now() || hours
    }

    /// "Do not disturb" was turned on, or a focus session is going on.
    pub fn quiet_now(&self) -> bool {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        self.quiet || now.is_ok_and(|d| d.as_secs() < self.quiet_until)
    }

    /// The tiles of quick settings in their order, as places in [`QUICK_TILES`].
    pub fn quick_tiles(&self) -> Vec<usize> {
        let mut v = Vec::new();
        for name in &self.quick_tiles {
            let at = QUICK_TILES.iter().position(|(n, _)| n == name);
            if let Some(i) = at.filter(|i| !v.contains(i)) {
                v.push(i);
            }
        }
        match v.is_empty() {
            true => (0..QUICK_USUAL).collect(),
            false => v,
        }
    }

    /// Chooses them.
    pub fn set_quick_tiles(&mut self, tiles: &[usize]) {
        let usual = tiles.iter().copied().eq(0..QUICK_USUAL);
        let names = tiles.iter().filter_map(|i| QUICK_TILES.get(*i));
        self.quick_tiles = match usual {
            true => Vec::new(),
            false => names.map(|(n, _)| n.to_string()).collect(),
        };
    }

    /// Whether a notification of the app with this id shows a banner, at this minute of the
    /// day, and where an app may fill the screen.
    pub fn banner_from(&self, app_id: &str, minute: u16, fullscreen: bool) -> bool {
        let among = |apps: &[String]| apps.iter().any(|a| a == app_id);
        let quiet = self.quiet_at(minute) || (fullscreen && self.quiet_fullscreen);
        !among(&self.quiet_apps) && (among(&self.loud_apps) || !quiet)
    }

    pub fn path() -> Option<PathBuf> {
        Some(
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("CrowShell")
                .join("settings.ini"),
        )
    }

    /// Reads the user's settings (defaults if there is no file yet).
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| crate::file::load(&p))
            .map(|t| Self::parse(&t).0)
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        crate::file::save(&p, &self.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let s = Settings::default();
        let (back, problems) = Settings::parse(&s.to_text());
        assert_eq!(back, s);
        assert!(problems.is_empty());
    }

    #[test]
    fn parses_values_and_keeps_unknown_lines() {
        let (s, problems) = Settings::parse(
            "\u{FEFF}dock.display = 1\ndock.replace_taskbar=off\nfuture.key = x\n# comment\n",
        );
        assert_eq!(s.dock_display, DockDisplay::Index(1));
        assert!(!s.replace_taskbar);
        assert!(problems.is_empty());
        assert!(s.to_text().contains("future.key = x"));
        let page = "start.web = on\nstart.web_page = https://example.com/?q=%s\n";
        let (s, problems) = Settings::parse(page);
        assert!(problems.is_empty() && s.web && s.web_page.contains("example"));
        assert_eq!(Settings::parse(&s.to_text()).0, s);
        assert_eq!(
            Settings::parse("start.web_page = file:///C:/%s\n").1.len(),
            1
        );
        let (s, _) = Settings::parse("tasks.details_columns = pid,cpu\n");
        assert_eq!(s.tasks_details_columns, "pid,cpu");
        let (s, _) = Settings::parse("tasks.sort = users:cpu:down\n");
        let (s, _) = Settings::parse(&s.to_text());
        assert_eq!(s.tasks_sort, "users:cpu:down");
        assert_eq!(Settings::parse(&s.to_text()).0, s);
        let (s, _) = Settings::parse("glass.on = yes\nglass.effect = frosted\nglass.tint = 101\n");
        assert!(s.aero_glass);
        let (s, problems) = Settings::parse("notify.quiet_apps = A.b!App; C\n");
        assert_eq!(s.quiet_apps, ["A.b!App", "C"]);
        assert!(!s.banner_from("C", 0, false) && s.banner_from("D", 0, false));
        assert_eq!(Settings::parse(&s.to_text()), (s, problems));
        let (s, _) = Settings::parse("glass.on = yes\nglass.effect = frosted\nglass.tint = 101\n");
        assert_eq!((s.glass_effect, s.glass_tint), (GlassEffect::Frosted, 50));
    }

    #[test]
    fn quiet_hours_let_some_apps_through() {
        let (s, problems) = Settings::parse(
            "notify.quiet_hours = 22:00-07:00\nnotify.loud_apps = Alarm; Mom\n\
             notify.silent_apps = Chat\n",
        );
        assert!(problems.is_empty());
        let focus = Settings {
            quiet_until: u64::MAX,
            ..Settings::default()
        };
        assert!(focus.quiet_now() && focus.quiet_at(600));
        assert_eq!(Settings::parse(&focus.to_text()).0, focus);
        let over = Settings {
            quiet_until: 1000,
            ..focus
        };
        assert!(!over.quiet_now());
        assert!(s.quiet_at(23 * 60) && s.quiet_at(0) && !s.quiet_at(7 * 60));
        assert!(!s.banner_from("Chat", 0, false) && s.banner_from("Alarm", 0, true));
        assert!(s.banner_from("Chat", 12 * 60, false));
        assert!(!s.banner_from("Chat", 12 * 60, true) && s.banner_from("Alarm", 0, true));
        let s = Settings {
            quiet_fullscreen: false,
            ..s
        };
        assert!(s.banner_from("Chat", 12 * 60, true));
        assert_eq!(Settings::parse(&s.to_text()).0, s);
        let (games, problems) = Settings::parse("keys.win_off_in_games = yes\n");
        assert!(games.win_off_in_games && problems.is_empty());
        assert!(!Settings::default().win_off_in_games);
        assert_eq!(Settings::parse(&games.to_text()).0, games);
    }

    #[test]
    fn displays_keep_their_colors() {
        let (s, _) = Settings::parse("display.colors = A#1&2|120|-5|90|100|95|80; bad|1\n");
        assert_eq!(s.screen_colors.len(), 1);
        assert_eq!(s.screen_colors[0].gains, [100, 95, 80]);
        assert!(!s.screen_colors[0].plain() && ScreenColors::of("x").plain());
        assert_eq!(Settings::parse(&s.to_text()).0, s);
    }

    #[test]
    fn quick_settings_have_the_tiles_one_chose() {
        let mut s = Settings::default();
        assert_eq!(s.quick_tiles(), (0..9).collect::<Vec<_>>());
        s.set_quick_tiles(&[11, 0, 9]);
        let (back, _) = Settings::parse(&s.to_text());
        assert_eq!(back.quick_tiles(), [11, 0, 9]);
        s.set_quick_tiles(&[0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(s.quick_tiles.is_empty());
        let (odd, _) = Settings::parse("quick.tiles = nonsense; vpn; vpn");
        assert_eq!(odd.quick_tiles(), [11]);
    }

    #[test]
    fn colors_are_hex() {
        assert_eq!(parse_color("#1a2B3c"), Some((0x1A, 0x2B, 0x3C)));
        assert_eq!(parse_color("000010"), Some((0, 0, 16)));
        assert!(parse_color("#fff").is_none() && parse_color("red").is_none());
        let s = Settings {
            glass_color: Some((1, 2, 3)),
            accent: Some((200, 0, 16)),
            theme: "Aero".into(),
            theme_sounds: false,
            ..Default::default()
        };
        assert_eq!(Settings::parse(&s.to_text()).0, s);
    }

    #[test]
    fn wallpaper_folders_are_a_list() {
        let (s, problems) =
            Settings::parse("wallpaper.folders = C:\\a b | D:\\c=d |\nwallpaper.seconds = 1\n");
        assert_eq!(s.wallpaper_folders, ["C:\\a b", "D:\\c=d"]);
        assert_eq!(s.wallpaper_seconds, 600);
        assert_eq!(problems.len(), 1);
        assert_eq!(Settings::parse(&s.to_text()).0, s);
        let none = Settings::default();
        assert_eq!(Settings::parse(&none.to_text()).0, none);
    }

    #[test]
    fn the_dock_is_where_and_how_it_was_asked_for() {
        let (s, problems) = Settings::parse(
            "dock.edge = left
dock.size = large
dock.combine = when_full
dock.style = pill
             clock.zones = Tokyo|Tokyo Standard Time; Bad; New York|Eastern Standard Time
",
        );
        assert_eq!((s.dock_edge, s.dock_size), (Edge::Left, DockSize::Large));
        assert_eq!(s.combine, Combine::WhenFull);
        assert_eq!(s.dock_style, DockStyle::Floating);
        assert_eq!(problems.len(), 1);
        assert_eq!(s.zones.len(), 2);
        assert_eq!(s.zones[1].1, "Eastern Standard Time");
        assert_eq!(Settings::parse(&s.to_text()).0, s);
    }

    #[test]
    fn windows_are_arranged_as_chosen() {
        let (s, problems) = Settings::parse(
            "windows.snap_bar = on\ndesktops.everywhere = C:\\a.exe | D:\\b c.exe |\n\
             windows.snap = perhaps\n",
        );
        assert!(s.snap_bar && s.snap && s.desktops && !s.snap_assist);
        assert_eq!(s.desktops_everywhere, ["C:\\a.exe", "D:\\b c.exe"]);
        assert_eq!(problems.len(), 1);
        assert_eq!(Settings::parse(&s.to_text()).0, s);
    }

    #[test]
    fn what_is_put_in_is_played_as_chosen() {
        let (s, problems) =
            Settings::parse("autoplay.usb = open\nautoplay.card = import\nautoplay.disc = eat\n");
        assert_eq!(s.autoplay_usb, PlugIn::Open);
        assert_eq!(s.autoplay_card, PlugIn::Import);
        assert_eq!(s.autoplay_disc, PlugIn::Ask);
        assert_eq!(problems.len(), 1);
        assert_eq!(Settings::parse(&s.to_text()).0, s);
    }

    #[test]
    fn bad_values_fall_back_and_are_reported() {
        let (s, problems) = Settings::parse("dock.tooltips = maybe\ngarbage\n");
        assert!(s.tooltips);
        assert_eq!(problems.len(), 2);
    }
}

/// Damaged files are read as far as they make sense, and what was read is what is written.
#[cfg(test)]
mod damaged {
    use super::fuzz::{Rng, rounds};
    use super::*;
    use std::fmt::Debug;

    fn all<T: PartialEq + Debug>(
        samples: &[&str],
        read: impl Fn(&str) -> T,
        write: impl Fn(&T) -> String,
    ) {
        for seed in 0..rounds(150) {
            let mut g = Rng::new(seed);
            let text = {
                let s = *g.pick(samples);
                g.damage_text(s)
            };
            let a = read(&write(&read(&text)));
            let b = read(&write(&a));
            let (one, two) = (write(&a), write(&b));
            let odd = one.lines().zip(two.lines()).find(|(a, b)| a != b);
            assert!(a == b, "{seed}: {odd:?} {} {}", one.len(), two.len());
        }
    }

    #[test]
    fn files_are_read_and_written_the_same() {
        let usual = Settings::default().to_text();
        let more = "dock.edge = left\ndock.size = large\nclock.zones = Tokyo|Tokyo Standard Time; \
                    NY|Eastern\nnotify.quiet_hours = 22:00-07:00\nnotify.loud_apps = A; B\n\
                    display.colors = A#1&2|120|-5|90|100|95|80\ntheme = Aero\naccent = #102030\n\
                    wallpaper.folders = C:\\a | D:\\b\ndesktops.everywhere = C:\\x.exe\n\
                    quick.tiles = wifi; vpn\npower.battery = x\npower.games = a.exe\n\
                    bar.numbers = cpu\nbar.cards = clock, date\nbar.clock_time = HH:mm:ss\n";
        all(&[&usual, more], |t| Settings::parse(t).0, Settings::to_text);
        let mut t = terminal::Terminal::default();
        t.schemes = terminal::Scheme::built_in();
        let text = t.to_text() + "[profile cmd]\ncommand = cmd\n[else]\na = b\nc\n";
        all(&[&text], terminal::Terminal::parse, |t| t.to_text());
        let text = saver::Saver::default().to_text();
        all(&[&text], saver::Saver::parse, |t| t.to_text());
        let text = magnifier::Magnifier::default().to_text();
        all(&[&text], magnifier::Magnifier::parse, |t| t.to_text());
        let text = colors::Colors::default().to_text() + "past = #102030 #405060\n";
        all(&[&text], colors::Colors::parse, |t| t.to_text());
        let text = "A = 0,0,2500,10000; 2500,0,7500,5000\nB = 0,0,10000,5000\n";
        all(&[text], zones::Zones::parse, |t| t.to_text());
        let mut u = usbscreen::UsbScreens::default();
        u.get_mut("202551DDCA23").on = true;
        u.get_mut("X").turn = Some(90);
        let text = u.to_text();
        all(&[&text], usbscreen::UsbScreens::parse, |t| t.to_text());
        let text = "A.name = bar\nA.turn = 180\nA.status = Showing\nA.trouble = false\n";
        all(&[text], usbscreen::State::parse, |t| t.to_text());
    }
}
