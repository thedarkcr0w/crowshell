//! USB screens with gadgets on them (Thermalright's Trofeo Vision bar):
//! `%LOCALAPPDATA%\CrowShell\usbscreen.ini`, written by Settings and read by the process that
//! draws them (`crowshell-gadgets --usb-screen`), which the dock starts when one is on. What
//! that process found out about each screen it writes to `usbscreen-state.ini` for Settings.

use std::path::PathBuf;

/// Raised (a named event) when the settings were saved: the process that draws reads them.
pub const CHANGED: &str = "CrowShell.UsbScreen.Changed";
/// Raised to have the process that draws send a test picture to the screens that are on, or
/// to the one `crowshell-gadgets --usb-screen --test <serial>` names.
pub const TEST: &str = "CrowShell.UsbScreen.Test";

/// Gadgets that fit a wide strip: their keys (as `crowshell-gadgets --add` takes them) and
/// names, in the order they are offered.
pub const CHOICES: [(&str, &str); 22] = [
    ("time:thin", "Thin Time"),
    ("time:horizon", "Horizon"),
    ("time:neon", "Neon"),
    ("time:flip", "Flip Clock"),
    ("time:dual", "Two Places"),
    ("clock", "Clock"),
    ("month:week", "Week"),
    ("month:date", "Big Date"),
    ("calendar", "Calendar"),
    ("cpu", "CPU"),
    ("gpu", "Graphics Card"),
    ("memory", "Memory"),
    ("disk", "Disks"),
    ("network", "Network"),
    ("system", "All in One"),
    ("sensors", "Temperatures and Fans"),
    ("programs", "Busiest Programs"),
    ("meter", "CPU Meter"),
    ("strip", "PC Line"),
    ("drives", "Drives"),
    ("playing", "Now Playing"),
    ("song:wide", "Song Bar"),
];

/// The name of a gadget of [`CHOICES`], or its key.
pub fn name_of(key: &str) -> &str {
    CHOICES.iter().find(|c| c.0 == key).map_or(key, |c| c.1)
}

/// How gadgets share the strip.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Layout {
    /// Each gets as wide a part of it.
    #[default]
    Equal,
    /// All as large as the shortest one lets them be, side by side.
    Same,
}

impl Layout {
    pub const ALL: [(Layout, &'static str, &'static str); 2] = [
        (Layout::Equal, "equal", "Equal widths"),
        (Layout::Same, "same", "Same size"),
    ];

    fn key(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|l| l.0 == self)
            .map_or("equal", |l| l.1)
    }
}

/// Most gadgets on one screen.
pub const MOST_GADGETS: usize = 8;
/// What can be chosen: how often the picture is sent again when nothing changed (the screen
/// shows its own logo two or three seconds after the last one), in milliseconds, and how
/// many new pictures a second there may be at most.
pub const RESENDS: [u32; 3] = [250, 500, 1000];
pub const RATES: [u32; 4] = [1, 2, 5, 10];

/// One screen's settings.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Screen {
    /// Its serial number, which tells it from others.
    pub serial: String,
    pub on: bool,
    /// How far the picture is turned, clockwise in degrees (0, 90, 180, 270); `None`: as the
    /// screen says it is built in.
    pub turn: Option<u32>,
    /// 462 rows, as Thermalright's own app sends, instead of 480.
    pub short: bool,
    /// Percent of full brightness: the pixels are darkened.
    pub brightness: u32,
    /// JPEG quality in percent, lowered when a picture would be too large.
    pub quality: u32,
    /// New pictures a second, at most.
    pub rate: u32,
    /// Milliseconds after which the last picture is sent again.
    pub resend: u32,
    pub layout: Layout,
    /// Keys of [`CHOICES`], left to right.
    pub gadgets: Vec<String>,
}

impl Screen {
    pub fn new(serial: &str) -> Self {
        Self {
            serial: serial.into(),
            on: false,
            turn: None,
            short: true,
            brightness: 100,
            quality: 90,
            rate: 2,
            resend: 1000,
            layout: Layout::Equal,
            gadgets: ["time:thin", "cpu", "gpu", "memory"]
                .map(String::from)
                .into(),
        }
    }

    fn set(&mut self, key: &str, v: &str) {
        let flag = |now: bool| match v {
            "true" => true,
            "false" => false,
            _ => now,
        };
        let number = |now: u32, a: u32, b: u32| v.parse::<u32>().map_or(now, |n| n.clamp(a, b));
        match key {
            "on" => self.on = flag(self.on),
            "turn" => {
                self.turn = match v {
                    "auto" => None,
                    _ => match v.parse::<u32>() {
                        Ok(d @ (0 | 90 | 180 | 270)) => Some(d),
                        _ => self.turn,
                    },
                }
            }
            "short" => self.short = flag(self.short),
            "brightness" => self.brightness = number(self.brightness, 10, 100),
            "quality" => self.quality = number(self.quality, 50, 100),
            "rate" => self.rate = number(self.rate, 1, 10),
            "resend" => self.resend = number(self.resend, 100, 1000),
            "layout" => {
                let found = Layout::ALL.iter().find(|l| l.1 == v);
                self.layout = found.map_or(self.layout, |l| l.0);
            }
            "gadgets" => {
                self.gadgets = v
                    .split(',')
                    .map(str::trim)
                    .filter(|k| CHOICES.iter().any(|c| c.0 == *k))
                    .take(MOST_GADGETS)
                    .map(String::from)
                    .collect();
            }
            _ => {}
        }
    }

    fn to_text(&self) -> String {
        let s = &self.serial;
        let turn = self.turn.map_or("auto".to_string(), |d| d.to_string());
        format!(
            "{s}.on = {}\n{s}.turn = {turn}\n{s}.short = {}\n{s}.brightness = {}\n\
             {s}.quality = {}\n{s}.rate = {}\n{s}.resend = {}\n{s}.layout = {}\n\
             {s}.gadgets = {}\n",
            self.on,
            self.short,
            self.brightness,
            self.quality,
            self.rate,
            self.resend,
            self.layout.key(),
            self.gadgets.join(", "),
        )
    }
}

/// The settings of every screen that was set up.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct UsbScreens {
    pub screens: Vec<Screen>,
}

/// Whether a serial number can be a key: no separators of the file in it.
fn fits(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() <= 64
        && serial
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_&{}".contains(c))
}

fn path_of(name: &str) -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    Some(local.join("CrowShell").join(name))
}

impl UsbScreens {
    pub fn path() -> Option<PathBuf> {
        path_of("usbscreen.ini")
    }

    /// Reads `serial.key = value` lines; what is wrong stays as it usually is.
    pub fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let Some((serial, key)) = k.trim().rsplit_once('.') else {
                continue;
            };
            if !fits(serial) {
                continue;
            }
            all.get_mut(serial).set(key, v.trim());
        }
        all
    }

    pub fn to_text(&self) -> String {
        self.screens.iter().map(Screen::to_text).collect()
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| crate::file::load(&p))
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        crate::file::save(&p, &self.to_text())
    }

    /// A screen's settings, as they usually are when it was never set up.
    pub fn get(&self, serial: &str) -> Screen {
        let found = self.screens.iter().find(|s| s.serial == serial);
        found.cloned().unwrap_or_else(|| Screen::new(serial))
    }

    /// A screen's settings, to change them (made when there are none: only for a serial
    /// number that [`fits`]).
    pub fn get_mut(&mut self, serial: &str) -> &mut Screen {
        let i = match self.screens.iter().position(|s| s.serial == serial) {
            Some(i) => i,
            None => {
                self.screens.push(Screen::new(serial));
                self.screens.len() - 1
            }
        };
        &mut self.screens[i]
    }

    /// Whether a screen is to be drawn on: the process that draws them should run.
    pub fn any_on(&self) -> bool {
        self.screens.iter().any(|s| s.on)
    }
}

/// A screen is on: the dock starts the process that draws on them.
pub fn wanted() -> bool {
    UsbScreens::load().any_on()
}

/// What the process that draws found out about a screen.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Seen {
    pub serial: String,
    /// What the screen is, from its answer to the handshake ("" until there was one).
    pub name: String,
    /// The turn its answer asks for (what "as the screen says" is).
    pub turn: u32,
    /// Its size as its maker's app draws it, 0 x 0 until it answered; the rows of the shorter
    /// picture (`height` when there is no such choice); how far its pictures are turned
    /// before they are sent (`crow_win32::usbscreen::Panel`).
    pub width: u32,
    pub height: u32,
    pub short: u32,
    pub base: u32,
    /// No screen of its model was ever tried by CrowShell.
    pub untested: bool,
    /// How it goes, in words: "Showing 3 gadgets", "In use by another app" ...
    pub status: String,
    /// Whether `status` is bad news.
    pub trouble: bool,
}

/// Everything [`Seen`].
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct State {
    pub seen: Vec<Seen>,
}

impl State {
    pub fn path() -> Option<PathBuf> {
        path_of("usbscreen-state.ini")
    }

    pub fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for line in text.trim_start_matches('\u{FEFF}').lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let Some((serial, key)) = k.trim().rsplit_once('.') else {
                continue;
            };
            if !fits(serial) {
                continue;
            }
            let s = all.get_mut(serial);
            let v = v.trim();
            match key {
                "name" => s.name = v.into(),
                "turn" => {
                    let d = v.parse().ok().filter(|d| [0, 90, 180, 270].contains(d));
                    s.turn = d.unwrap_or(0);
                }
                "status" => s.status = v.into(),
                "trouble" => s.trouble = v == "true",
                "size" => {
                    let size = v.split_once('x').and_then(|(w, h)| {
                        let n = |t: &str| t.trim().parse::<u32>().ok().filter(|n| *n <= 8192);
                        Some((n(w)?, n(h)?))
                    });
                    (s.width, s.height) = size.unwrap_or((0, 0));
                }
                "short" => s.short = v.parse().ok().filter(|n| *n <= 8192).unwrap_or(0),
                "base" => {
                    let d = v.parse().ok().filter(|d| [0, 90, 180, 270].contains(d));
                    s.base = d.unwrap_or(0);
                }
                "untested" => s.untested = v == "true",
                _ => {}
            }
        }
        all
    }

    pub fn to_text(&self) -> String {
        let one_line = |t: &str| t.replace(['\r', '\n'], " ");
        self.seen
            .iter()
            .map(|s| {
                let k = &s.serial;
                format!(
                    "{k}.name = {}\n{k}.turn = {}\n{k}.status = {}\n{k}.trouble = {}\n\
                     {k}.size = {}x{}\n{k}.short = {}\n{k}.base = {}\n{k}.untested = {}\n",
                    one_line(&s.name),
                    s.turn,
                    one_line(&s.status),
                    s.trouble,
                    s.width,
                    s.height,
                    s.short,
                    s.base,
                    s.untested,
                )
            })
            .collect()
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| crate::file::load(&p))
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        crate::file::save(&p, &self.to_text())
    }

    pub fn get(&self, serial: &str) -> Option<&Seen> {
        self.seen.iter().find(|s| s.serial == serial)
    }

    pub fn get_mut(&mut self, serial: &str) -> &mut Seen {
        let i = match self.seen.iter().position(|s| s.serial == serial) {
            Some(i) => i,
            None => {
                self.seen.push(Seen {
                    serial: serial.into(),
                    ..Default::default()
                });
                self.seen.len() - 1
            }
        };
        &mut self.seen[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_go_round() {
        let mut all = UsbScreens::default();
        let s = all.get_mut("202551DDCA23");
        s.on = true;
        s.turn = Some(180);
        s.short = false;
        s.brightness = 40;
        s.quality = 75;
        s.rate = 5;
        s.resend = 500;
        s.layout = Layout::Same;
        s.gadgets = vec!["clock".into(), "song:wide".into()];
        all.get_mut("OTHER");
        let text = all.to_text();
        let back = UsbScreens::parse(&text);
        assert_eq!(back, all);
        assert!(back.any_on());
        assert_eq!(back.get("OTHER"), Screen::new("OTHER"));
        assert_eq!(back.get("missing"), Screen::new("missing"));
    }

    #[test]
    fn wrong_values_fall_back() {
        let text = "X1.on = maybe\nX1.turn = 45\nX1.brightness = 0\nX1.quality = 500\n\
                    X1.rate = -1\nX1.resend = 5000\nX1.layout = round\n\
                    X1.gadgets = cpu, nothing, cpu, gpu\nbad line\n.on = true\n\
                    a=b.on = true\nX1.turn = auto\n";
        let all = UsbScreens::parse(text);
        let s = all.get("X1");
        assert!(!s.on);
        assert_eq!(s.turn, None);
        assert_eq!(
            (s.brightness, s.quality, s.rate, s.resend),
            (10, 100, 2, 1000)
        );
        assert_eq!(s.layout, Layout::Equal);
        assert_eq!(s.gadgets, ["cpu", "cpu", "gpu"]);
        assert_eq!(all.screens.len(), 1);
        let many = format!("X2.gadgets = {}", ["cpu"; 20].join(","));
        assert_eq!(
            UsbScreens::parse(&many).get("X2").gadgets.len(),
            MOST_GADGETS
        );
    }

    #[test]
    fn state_goes_round() {
        let mut st = State::default();
        let s = st.get_mut("202551DDCA23");
        s.name = "Thermalright 9.16\u{201d} bar".into();
        s.turn = 180;
        s.status = "In use by another app\r\n(close it)".into();
        s.trouble = true;
        (s.width, s.height, s.short, s.base, s.untested) = (1280, 480, 480, 90, true);
        let name = s.name.clone();
        let back = State::parse(&st.to_text());
        let b = back.get("202551DDCA23").unwrap();
        assert_eq!((b.turn, b.trouble), (180, true));
        assert_eq!(
            (b.width, b.height, b.short, b.base, b.untested),
            (1280, 480, 480, 90, true)
        );
        // Sizes that make no sense are none.
        let odd = State::parse("X.size = 99999x1\nX.base = 45\nX.short = -1\nY.size = 3\n");
        let x = odd.get("X").unwrap();
        assert_eq!((x.width, x.height, x.base, x.short), (0, 0, 0, 0));
        assert_eq!(b.status, "In use by another app  (close it)");
        assert_eq!(b.name, name);
    }

    #[test]
    fn every_choice_has_a_name() {
        for (k, n) in CHOICES {
            assert_eq!(name_of(k), n);
        }
        assert_eq!(name_of("x"), "x");
    }
}
