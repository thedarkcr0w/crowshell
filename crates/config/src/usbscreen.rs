//! USB screens with gadgets on them (Thermalright's Trofeo Vision bar):
//! `%LOCALAPPDATA%\CrowShell\usbscreen.ini`, written by Settings and read by the process that
//! draws them (`crowshell-gadgets --usb-screen`), which the dock starts when one is on. What
//! that process found out about each screen it writes to `usbscreen-state.ini` for Settings.
//!
//! Gadgets go where the automatic layout puts them, or where the user put them in Settings'
//! editor ([`Place`]: parts of the screen, so a place stays when the screen's size changes).
//! Behind them is a color, a picture, an animated GIF or a film ([`Backdrop`]).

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

/// The edge the automatic layout leaves around the gadgets, of the screen's short side.
const EDGE: f32 = 0.05;
/// Gadgets are never drawn more than so many times their size by the automatic layout.
pub const MOST_SCALE: f32 = 4.0;

/// A screen no more than this many times as long as it is wide has its gadgets in rows and
/// columns ([`grid`]), not in one line.
const SQUARISH: f32 = 2.2;

/// Where the automatic layout puts gadgets of these sizes on a screen of `size` (pure): the
/// top left corner of each and how many times its size it is drawn. A long screen has them
/// side by side (one under the other when it stands); a squarer one in rows and columns.
pub fn places(sizes: &[(f32, f32)], layout: Layout, size: (f32, f32)) -> Vec<(f32, f32, f32)> {
    let n = sizes.len();
    if n == 0 || size.0 <= 0.0 || size.1 <= 0.0 {
        return Vec::new();
    }
    if n > 1 && size.0.max(size.1) / size.0.min(size.1) <= SQUARISH {
        return grid(sizes, layout, size);
    }
    // Along: the long side; across: the short one.
    let upright = size.1 > size.0;
    let (long, short) = if upright { (size.1, size.0) } else { size };
    let along = |s: (f32, f32)| if upright { s.1 } else { s.0 };
    let across = |s: (f32, f32)| if upright { s.0 } else { s.1 };
    let edge = short * EDGE;
    let room = short - 2.0 * edge;
    let scales: Vec<f32> = match layout {
        Layout::Equal => {
            let part = long / n as f32 - 2.0 * edge;
            sizes
                .iter()
                .map(|s| (part / along(*s).max(1.0)).min(room / across(*s).max(1.0)))
                .collect()
        }
        Layout::Same => {
            let s = sizes
                .iter()
                .map(|s| room / across(*s).max(1.0))
                .fold(f32::MAX, f32::min);
            let wide: f32 = sizes.iter().map(|z| along(*z)).sum();
            let fits = (long - (n as f32 + 1.0) * edge) / wide.max(1.0);
            vec![s.min(fits); n]
        }
    };
    let scales: Vec<f32> = scales.iter().map(|s| s.clamp(0.05, MOST_SCALE)).collect();
    let mut out = Vec::with_capacity(n);
    match layout {
        Layout::Equal => {
            let part = long / n as f32;
            for (i, (s, k)) in sizes.iter().zip(&scales).enumerate() {
                let (a, c) = (along(*s) * k, across(*s) * k);
                let at = part * i as f32 + (part - a) / 2.0;
                let cross = (short - c) / 2.0;
                out.push((at, cross, *k));
            }
        }
        Layout::Same => {
            let used: f32 = sizes.iter().zip(&scales).map(|(s, k)| along(*s) * k).sum();
            let gap = (long - used) / (n as f32 + 1.0);
            let mut at = gap;
            for (s, k) in sizes.iter().zip(&scales) {
                let cross = (short - across(*s) * k) / 2.0;
                out.push((at, cross, *k));
                at += along(*s) * k + gap;
            }
        }
    }
    if upright {
        out.iter_mut().for_each(|p| (p.0, p.1) = (p.1, p.0));
    }
    out
}
/// What can be chosen: how often the picture is sent again when nothing changed (the screen
/// shows its own logo two or three seconds after the last one), in milliseconds, and how
/// many new pictures a second there may be at most.
pub const RESENDS: [u32; 3] = [250, 500, 1000];
pub const RATES: [u32; 4] = [1, 2, 5, 10];

/// Where a gadget is on the screen, as the user sees it: its box, in parts of the screen's
/// width and height from the top left corner. The gadget is drawn as large as fits in it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The smallest a box can be, of the screen.
pub const LEAST_PART: f32 = 0.02;

impl Place {
    /// Within the screen and no smaller than [`LEAST_PART`]; `None` for what is no number.
    pub fn kept_in(self) -> Option<Self> {
        let all = [self.x, self.y, self.w, self.h];
        if all.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let w = self.w.clamp(LEAST_PART, 1.0);
        let h = self.h.clamp(LEAST_PART, 1.0);
        Some(Self {
            x: self.x.clamp(0.0, 1.0 - w),
            y: self.y.clamp(0.0, 1.0 - h),
            w,
            h,
        })
    }

    /// Its box on a screen of `size` pixels.
    pub fn on(self, size: (f32, f32)) -> (f32, f32, f32, f32) {
        (
            self.x * size.0,
            self.y * size.1,
            self.w * size.0,
            self.h * size.1,
        )
    }

    /// A box of `size` pixels' screen, as a place.
    pub fn of(b: (f32, f32, f32, f32), size: (f32, f32)) -> Self {
        let (sw, sh) = (size.0.max(1.0), size.1.max(1.0));
        Self {
            x: b.0 / sw,
            y: b.1 / sh,
            w: b.2 / sw,
            h: b.3 / sh,
        }
    }

    /// Where a gadget of `natural` size goes in this box on a screen of `size` pixels: its
    /// top left corner and how many times its size it is drawn (as large as fits, in the
    /// middle of the box).
    pub fn fitted(self, natural: (f32, f32), size: (f32, f32)) -> (f32, f32, f32) {
        let (x, y, w, h) = self.on(size);
        let (nw, nh) = (natural.0.max(1.0), natural.1.max(1.0));
        let s = (w / nw).min(h / nh).clamp(0.01, MOST_SCALE * 4.0);
        (x + (w - nw * s) / 2.0, y + (h - nh * s) / 2.0, s)
    }

    fn to_text(self) -> String {
        format!("{:.4} {:.4} {:.4} {:.4}", self.x, self.y, self.w, self.h)
    }

    fn parse(t: &str) -> Option<Self> {
        let v: Vec<f32> = t
            .split_whitespace()
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        let [x, y, w, h] = v[..] else { return None };
        Self { x, y, w, h }.kept_in()
    }
}

/// How a picture or film fills the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Fit {
    /// All of the screen; what is wider or taller than it is cut off.
    #[default]
    Fill,
    /// All of the picture, with bars of the color beside it.
    Fit,
    /// All of the picture on all of the screen, out of shape.
    Stretch,
}

impl Fit {
    pub const ALL: [(Fit, &'static str, &'static str); 3] = [
        (Fit::Fill, "fill", "Fill"),
        (Fit::Fit, "fit", "Fit"),
        (Fit::Stretch, "stretch", "Stretch"),
    ];

    fn key(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|f| f.0 == self)
            .map_or("fill", |f| f.1)
    }
}

/// What a background file is, by its name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Picture,
    /// A GIF: a picture, or one that moves.
    Gif,
    Film,
}

/// The kinds of files a background can be, for the file picker.
pub const PICTURES: &str = "*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.tif;*.tiff;*.gif";
pub const FILMS: &str = "*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv;*.webm";

impl Kind {
    pub fn of(path: &str) -> Option<Kind> {
        let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
        let is = |list: &str| list.split(';').any(|p| p.trim_start_matches("*.") == ext);
        if ext == "gif" {
            Some(Kind::Gif)
        } else if is(PICTURES) {
            Some(Kind::Picture)
        } else if is(FILMS) {
            Some(Kind::Film)
        } else {
            None
        }
    }
}

/// Pictures a second a film or GIF may have on the screen, at most.
pub const SPEEDS: [u32; 5] = [5, 10, 15, 24, 30];

/// What is behind the gadgets.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Backdrop {
    /// A picture, GIF or film; empty: the color alone.
    pub file: String,
    /// `0xRRGGBB`: the screen without a file, and the bars beside a picture that fits.
    pub color: u32,
    pub fit: Fit,
    /// How much darker the picture is made, in percent (0 to 90), so gadgets stay readable.
    pub dim: u32,
    /// Pictures a second of a film or GIF, at most.
    pub fps: u32,
    /// A film or GIF begins again at its end; else it stays on its last picture.
    pub looped: bool,
    /// The graphics card decodes films (a quarter to a half of the processor time, some 60
    /// MB more memory for its driver); else the processor does.
    pub gpu: bool,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self {
            file: String::new(),
            color: 0,
            fit: Fit::Fill,
            dim: 0,
            fps: 15,
            looped: true,
            gpu: true,
        }
    }
}

impl Backdrop {
    /// What the file is; `None` without one.
    pub fn kind(&self) -> Option<Kind> {
        (!self.file.is_empty())
            .then(|| Kind::of(&self.file))
            .flatten()
    }
}

/// Where a picture of `src` pixels goes on a screen of `dst` ([`fit`], pure).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fitted {
    /// The size the whole picture is scaled to.
    pub scaled: (u32, u32),
    /// The part of the scaled picture that is seen: x, y, width, height.
    pub crop: (u32, u32, u32, u32),
    /// Where that part's top left corner is on the screen.
    pub at: (u32, u32),
}

/// How a picture of `src` pixels fills a screen of `dst` ones.
pub fn fit(src: (u32, u32), dst: (u32, u32), how: Fit) -> Fitted {
    let (sw, sh) = (f64::from(src.0.max(1)), f64::from(src.1.max(1)));
    let (dw, dh) = (dst.0.max(1), dst.1.max(1));
    let round = |v: f64| (v.round() as u32).max(1);
    match how {
        Fit::Stretch => Fitted {
            scaled: (dw, dh),
            crop: (0, 0, dw, dh),
            at: (0, 0),
        },
        Fit::Fill => {
            let s = (f64::from(dw) / sw).max(f64::from(dh) / sh);
            let (w, h) = (round(sw * s).max(dw), round(sh * s).max(dh));
            Fitted {
                scaled: (w, h),
                crop: ((w - dw) / 2, (h - dh) / 2, dw, dh),
                at: (0, 0),
            }
        }
        Fit::Fit => {
            let s = (f64::from(dw) / sw).min(f64::from(dh) / sh);
            let (w, h) = (round(sw * s).min(dw), round(sh * s).min(dh));
            Fitted {
                scaled: (w, h),
                crop: (0, 0, w, h),
                at: ((dw - w) / 2, (dh - h) / 2),
            }
        }
    }
}

/// Gadgets in rows and columns: as many columns as make them largest (the smallest of them,
/// or all with [`Layout::Same`]), each in the middle of its cell.
fn grid(sizes: &[(f32, f32)], layout: Layout, size: (f32, f32)) -> Vec<(f32, f32, f32)> {
    let n = sizes.len();
    let edge = size.0.min(size.1) * EDGE;
    let scales_for = |cols: usize| -> Vec<f32> {
        let rows = n.div_ceil(cols);
        let (cw, ch) = (size.0 / cols as f32, size.1 / rows as f32);
        let each: Vec<f32> = sizes
            .iter()
            .map(|s| {
                let k = ((cw - 2.0 * edge) / s.0.max(1.0)).min((ch - 2.0 * edge) / s.1.max(1.0));
                k.clamp(0.05, MOST_SCALE)
            })
            .collect();
        match layout {
            Layout::Equal => each,
            Layout::Same => vec![each.iter().copied().fold(f32::MAX, f32::min); n],
        }
    };
    // The most of the screen covered, as long as none is much smaller than the rest.
    let score = |k: &[f32]| -> f32 {
        let area: f32 = sizes.iter().zip(k).map(|(s, k)| s.0 * s.1 * k * k).sum();
        let least = k.iter().copied().fold(f32::MAX, f32::min);
        let most = k.iter().copied().fold(0.0, f32::max);
        area * (least / most.max(0.001)).sqrt()
    };
    let cols = (1..=n)
        .max_by(|a, b| score(&scales_for(*a)).total_cmp(&score(&scales_for(*b))))
        .unwrap_or(1);
    let rows = n.div_ceil(cols);
    let (cw, ch) = (size.0 / cols as f32, size.1 / rows as f32);
    let k = scales_for(cols);
    sizes
        .iter()
        .zip(k)
        .enumerate()
        .map(|(i, (s, k))| {
            let (col, row) = ((i % cols) as f32, (i / cols) as f32);
            // A last row that is not full is in the middle.
            let in_row = if i / cols == rows - 1 {
                n - cols * (rows - 1)
            } else {
                cols
            };
            let shift = (cols - in_row) as f32 * cw / 2.0;
            let x = shift + col * cw + (cw - s.0 * k) / 2.0;
            let y = row * ch + (ch - s.1 * k) / 2.0;
            (x, y, k)
        })
        .collect()
}

/// One screen's settings.
#[derive(Clone, PartialEq, Debug)]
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
    /// Where each of them is, when the user put them somewhere; empty (or not one for each):
    /// where [`Screen::layout`] puts them.
    pub places: Vec<Place>,
    pub backdrop: Backdrop,
    /// Gadgets stay on it while the PC is locked or the displays sleep (less often); off:
    /// it shows its own logo then.
    pub keep: bool,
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
            places: Vec::new(),
            backdrop: Backdrop::default(),
            keep: true,
        }
    }

    /// Whether the user put the gadgets where they are.
    pub fn placed_by_hand(&self) -> bool {
        !self.places.is_empty() && self.places.len() == self.gadgets.len()
    }

    /// Where gadgets of these natural sizes go on the screen of `size` pixels (upright, as
    /// the user sees it): top left corner and scale of each.
    pub fn where_they_go(&self, sizes: &[(f32, f32)], size: (f32, f32)) -> Vec<(f32, f32, f32)> {
        if self.placed_by_hand() && self.places.len() == sizes.len() {
            self.places
                .iter()
                .zip(sizes)
                .map(|(p, s)| p.fitted(*s, size))
                .collect()
        } else {
            places(sizes, self.layout, size)
        }
    }

    /// The boxes the gadgets of these sizes have now, also when the layout puts them.
    pub fn boxes(&self, sizes: &[(f32, f32)], size: (f32, f32)) -> Vec<Place> {
        if self.placed_by_hand() {
            return self.places.clone();
        }
        let at = places(sizes, self.layout, size);
        at.iter()
            .zip(sizes)
            .map(|((x, y, s), (w, h))| Place::of((*x, *y, w * s, h * s), size))
            .collect()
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
            "places" => {
                let all: Option<Vec<Place>> = v
                    .split(',')
                    .filter(|p| !p.trim().is_empty())
                    .map(Place::parse)
                    .collect();
                self.places = all.unwrap_or_default();
                self.places.truncate(MOST_GADGETS);
            }
            "keep" => self.keep = flag(self.keep),
            "background" => self.backdrop.file = v.into(),
            "color" => {
                let hex = v.trim_start_matches('#');
                if hex.len() == 6
                    && let Ok(c) = u32::from_str_radix(hex, 16)
                {
                    self.backdrop.color = c;
                }
            }
            "fit" => {
                let found = Fit::ALL.iter().find(|f| f.1 == v);
                self.backdrop.fit = found.map_or(self.backdrop.fit, |f| f.0);
            }
            "dim" => self.backdrop.dim = number(self.backdrop.dim, 0, 90),
            "fps" => self.backdrop.fps = number(self.backdrop.fps, 1, 30),
            "loop" => self.backdrop.looped = flag(self.backdrop.looped),
            "gpu" => self.backdrop.gpu = flag(self.backdrop.gpu),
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
        let places: Vec<String> = self.places.iter().map(|p| p.to_text()).collect();
        let b = &self.backdrop;
        format!(
            "{s}.on = {}\n{s}.turn = {turn}\n{s}.short = {}\n{s}.brightness = {}\n\
             {s}.quality = {}\n{s}.rate = {}\n{s}.resend = {}\n{s}.layout = {}\n\
             {s}.gadgets = {}\n{s}.places = {}\n{s}.keep = {}\n{s}.background = {}\n\
             {s}.color = {:06x}\n{s}.fit = {}\n{s}.dim = {}\n{s}.fps = {}\n{s}.loop = {}\n\
             {s}.gpu = {}\n",
            self.on,
            self.short,
            self.brightness,
            self.quality,
            self.rate,
            self.resend,
            self.layout.key(),
            self.gadgets.join(", "),
            places.join(", "),
            self.keep,
            b.file.replace(['\r', '\n'], ""),
            b.color & 0xFF_FFFF,
            b.fit.key(),
            b.dim,
            b.fps,
            b.looped,
            b.gpu,
        )
    }
}

/// The settings of every screen that was set up.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct UsbScreens {
    pub screens: Vec<Screen>,
    /// Gadgets are drawn from the PC's start, before anyone signed in (a scheduled task of
    /// Windows' runs a copy of the program that draws, as the system).
    pub before_sign_in: bool,
}

/// The line of [`UsbScreens::before_sign_in`].
const BEFORE_SIGN_IN: &str = "before_sign_in";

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
            if k.trim() == BEFORE_SIGN_IN {
                all.before_sign_in = v.trim() == "true";
                continue;
            }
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
        let mut t = String::new();
        if self.before_sign_in {
            t.push_str(&format!("{BEFORE_SIGN_IN} = true\n"));
        }
        t.extend(self.screens.iter().map(Screen::to_text));
        t
    }

    pub fn load() -> Self {
        Self::path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    /// The settings in another file (the copy the system's task reads, a check's).
    pub fn load_from(p: &std::path::Path) -> Self {
        crate::file::load(p)
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    /// The copy of the settings that is drawn from before anyone signs in
    /// (`%ProgramData%\CrowShell\usbscreen.ini`, which only administrators can write).
    pub fn machine_path() -> Option<PathBuf> {
        let data = PathBuf::from(std::env::var_os("ProgramData")?);
        Some(data.join("CrowShell").join("usbscreen.ini"))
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

/// The 9.16" bar's size and short rows, while a screen has not said what it is.
pub const BAR: (u32, u32, u32) = (1920, 480, 462);

/// The size a screen is drawn at, upright as the user sees it, and how far that is turned to
/// be sent (clockwise): of its settings and what it said of itself (as the program that draws
/// works it out from `crow_win32::usbscreen::Panel::wire`).
pub fn canvas(cfg: &Screen, seen: Option<&Seen>) -> (u32, u32, u32) {
    let (w, h, short, base) = match seen {
        Some(s) if s.width > 0 && s.height > 0 => (s.width, s.height, s.short, s.base),
        _ => (BAR.0, BAR.1, BAR.2, 0),
    };
    let rows = if cfg.short && short > 0 { short } else { h };
    // As it goes over the wire.
    let (w, h) = if base % 180 == 90 {
        (rows, w)
    } else {
        (w, rows)
    };
    let degrees = cfg.turn.unwrap_or_else(|| seen.map_or(0, |s| s.turn));
    match degrees {
        90 | 270 => (h, w, degrees),
        _ => (w, h, degrees),
    }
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
        // What is drawn: the bar's 462 rows unless asked for all, turned as it says or as the
        // user said; a screen sent standing is drawn lying.
        let bar = Seen {
            width: 1920,
            height: 480,
            short: 462,
            turn: 180,
            ..Default::default()
        };
        let mut cfg = Screen::new("x");
        assert_eq!(canvas(&cfg, Some(&bar)), (1920, 462, 180));
        assert_eq!(canvas(&cfg, None), (1920, 462, 0));
        cfg.short = false;
        assert_eq!(canvas(&cfg, Some(&bar)), (1920, 480, 180));
        cfg.turn = Some(90);
        assert_eq!(canvas(&cfg, Some(&bar)), (480, 1920, 90));
        cfg.turn = None;
        assert_eq!(canvas(&cfg, Some(b)), (480, 1280, 180));
        let standing = Seen {
            turn: 90,
            ..b.clone()
        };
        assert_eq!(canvas(&cfg, Some(&standing)), (1280, 480, 90));
        cfg.turn = Some(0);
        assert_eq!(canvas(&cfg, Some(&standing)), (480, 1280, 0));
        // A round screen of 480 x 480.
        let round = Seen {
            width: 480,
            height: 480,
            short: 480,
            ..Default::default()
        };
        cfg.turn = None;
        assert_eq!(canvas(&cfg, Some(&round)), (480, 480, 0));
        assert_eq!(b.status, "In use by another app  (close it)");
        assert_eq!(b.name, name);
    }

    #[test]
    fn places_and_backgrounds_go_round() {
        let mut all = UsbScreens {
            before_sign_in: true,
            ..Default::default()
        };
        let s = all.get_mut("A1");
        s.gadgets = vec!["clock".into(), "cpu".into()];
        s.places = vec![
            Place {
                x: 0.0,
                y: 0.1,
                w: 0.25,
                h: 0.8,
            },
            Place {
                x: 0.5,
                y: 0.0,
                w: 0.5,
                h: 1.0,
            },
        ];
        s.keep = false;
        s.backdrop = Backdrop {
            file: r"C:\Users\me\Videos\rain = calm.mp4".into(),
            color: 0x12ab34,
            fit: Fit::Fit,
            dim: 40,
            fps: 24,
            looped: false,
            gpu: false,
        };
        let back = UsbScreens::parse(&all.to_text());
        assert_eq!(back, all);
        assert!(back.get("A1").placed_by_hand());
        assert_eq!(back.get("A1").backdrop.kind(), Some(Kind::Film));
        // Not every gadget has a place: the layout puts them all.
        let mut s = back.get("A1");
        s.gadgets.push("gpu".into());
        assert!(!s.placed_by_hand());
        assert!(!UsbScreens::parse("A1.on = true").before_sign_in);
    }

    #[test]
    fn damaged_places_and_backgrounds_fall_back() {
        let text = "A.places = 0.1 0.1 0.2\nB.places = 0.1 0.1 0.2 0.2, x y z w\n\
                    C.places = -3 2 5 0, 0.5 0.5 0.6 0.6\nD.places = NaN 0 0.1 0.1\n\
                    E.color = 12345\nE.fit = cover\nE.dim = 95\nE.fps = 0\nE.loop = 2\n\
                    F.color = #FFeE01\n";
        let all = UsbScreens::parse(text);
        assert!(all.get("A").places.is_empty());
        assert!(all.get("B").places.is_empty());
        assert!(all.get("D").places.is_empty());
        // Kept within the screen and no smaller than the least.
        let c = all.get("C").places;
        assert_eq!(c.len(), 2);
        for p in &c {
            assert!(p.x >= 0.0 && p.y >= 0.0 && p.x + p.w <= 1.0001 && p.y + p.h <= 1.0001);
            assert!(p.w >= LEAST_PART && p.h >= LEAST_PART);
        }
        let e = all.get("E").backdrop;
        assert_eq!(
            (e.color, e.fit, e.dim, e.fps, e.looped),
            (0, Fit::Fill, 90, 1, true)
        );
        assert_eq!(all.get("F").backdrop.color, 0xFFEE01);
        assert_eq!(all.get("F").backdrop.kind(), None);
    }

    #[test]
    fn kinds_by_name() {
        assert_eq!(Kind::of(r"C:\a\b.JPG"), Some(Kind::Picture));
        assert_eq!(Kind::of("x.webp"), Some(Kind::Picture));
        assert_eq!(Kind::of("x.gif"), Some(Kind::Gif));
        assert_eq!(Kind::of("x.MKV"), Some(Kind::Film));
        assert_eq!(Kind::of("x.txt"), None);
        assert_eq!(Kind::of("noname"), None);
        assert_eq!(Kind::of(r"C:\a.b\c"), None);
    }

    #[test]
    fn backgrounds_fill_fit_and_stretch() {
        // A film of 16:9 on the 9.16" bar.
        let f = fit((1920, 1080), (1920, 462), Fit::Fill);
        assert_eq!(f.scaled, (1920, 1080));
        assert_eq!(f.crop, (0, 309, 1920, 462));
        assert_eq!(f.at, (0, 0));
        let f = fit((1920, 1080), (1920, 462), Fit::Fit);
        assert_eq!(f.scaled, (821, 462));
        assert_eq!(f.crop, (0, 0, 821, 462));
        assert_eq!(f.at, (549, 0));
        let f = fit((640, 480), (1920, 462), Fit::Stretch);
        assert_eq!(
            (f.scaled, f.crop, f.at),
            ((1920, 462), (0, 0, 1920, 462), (0, 0))
        );
        // Small pictures are made larger; a portrait one on a round screen.
        let f = fit((100, 50), (480, 480), Fit::Fill);
        assert_eq!((f.scaled, f.crop), ((960, 480), (240, 0, 480, 480)));
        let f = fit((1080, 1920), (480, 480), Fit::Fit);
        assert_eq!((f.scaled, f.at), ((270, 480), (105, 0)));
        // Nothing, or odd sizes, are no trouble.
        for how in [Fit::Fill, Fit::Fit, Fit::Stretch] {
            for (src, dst) in [
                ((0, 0), (1920, 462)),
                ((1, 10000), (320, 240)),
                ((5, 5), (0, 0)),
            ] {
                let f = fit(src, dst, how);
                let (dw, dh) = (dst.0.max(1), dst.1.max(1));
                assert!(f.crop.0 + f.crop.2 <= f.scaled.0 && f.crop.1 + f.crop.3 <= f.scaled.1);
                assert!(
                    f.at.0 + f.crop.2 <= dw && f.at.1 + f.crop.3 <= dh,
                    "{how:?} {src:?}"
                );
            }
        }
    }

    #[test]
    fn gadgets_go_in_their_boxes() {
        let size = (1920.0, 462.0);
        let p = Place {
            x: 0.5,
            y: 0.0,
            w: 0.25,
            h: 1.0,
        };
        // A wide gadget in a tall box: as wide as the box, in the middle of it.
        let (x, y, s) = p.fitted((200.0, 100.0), size);
        assert!((s - 2.4).abs() < 0.001);
        assert!((x - 960.0).abs() < 0.01 && (y - (462.0 - 240.0) / 2.0).abs() < 0.01);
        // The boxes the layout gives are where the gadgets are: one goes into the other.
        let mut cfg = Screen::new("x");
        cfg.gadgets = vec!["clock".into(), "cpu".into()];
        let sizes = [(130.0, 130.0), (220.0, 90.0)];
        let auto = cfg.where_they_go(&sizes, size);
        cfg.places = cfg.boxes(&sizes, size);
        assert!(cfg.placed_by_hand());
        let by_hand = cfg.where_they_go(&sizes, size);
        for (a, b) in auto.iter().zip(&by_hand) {
            assert!((a.0 - b.0).abs() < 0.5 && (a.1 - b.1).abs() < 0.5 && (a.2 - b.2).abs() < 0.01);
        }
        // The same places on a screen of another size: still in the same part of it.
        let other = cfg.where_they_go(&sizes, (1280.0, 480.0));
        assert!(other[1].0 > 640.0 * 0.9);
    }

    #[test]
    fn equal_widths_share_the_strip() {
        let sizes = [(200.0, 100.0), (100.0, 200.0), (300.0, 300.0)];
        let p = places(&sizes, Layout::Equal, (1920.0, 462.0));
        assert_eq!(p.len(), 3);
        for (i, ((x, y, s), (w, h))) in p.iter().zip(sizes).enumerate() {
            let part = 640.0 * i as f32;
            assert!(*x >= part && x + w * s <= part + 640.0 + 0.01, "{i}");
            assert!(*y >= 0.0 && y + h * s <= 462.0 + 0.01, "{i}");
            // As large as the part lets it be (within the edge).
            assert!(
                w * s > 600.0 - 2.0 * 23.1 - 1.0 || h * s > 462.0 - 2.0 * 23.1 - 1.0,
                "{i}"
            );
        }
    }

    #[test]
    fn same_size_side_by_side() {
        let sizes = [(200.0, 100.0), (100.0, 200.0)];
        let p = places(&sizes, Layout::Same, (1920.0, 462.0));
        assert_eq!(p[0].2, p[1].2);
        // The taller one fills the height, and they don't overlap.
        assert!((200.0 * p[1].2 - 462.0 * 0.9).abs() < 0.5);
        assert!(p[0].0 + 200.0 * p[0].2 < p[1].0);
        // Too many to fit at that height: smaller, still inside.
        let many = [(300.0, 100.0); 8];
        let p = places(&many, Layout::Same, (1920.0, 462.0));
        let end = p.last().map(|q| q.0 + 300.0 * q.2).unwrap();
        assert!(end <= 1920.0 && p[0].0 >= 0.0);
    }

    #[test]
    fn upright_strips_go_down() {
        let p = places(&[(100.0, 100.0); 2], Layout::Equal, (462.0, 1920.0));
        assert!(p[1].1 > p[0].1 && (p[0].0 - p[1].0).abs() < 0.01);
    }

    #[test]
    fn square_screens_have_rows_and_columns() {
        // Four meters on a square screen: two by two, much larger than in a line.
        let sizes = [(236.0, 160.0); 4];
        let p = places(&sizes, Layout::Equal, (480.0, 480.0));
        let xs: Vec<i32> = p.iter().map(|q| q.0.round() as i32).collect();
        let ys: Vec<i32> = p.iter().map(|q| q.1.round() as i32).collect();
        assert!(xs[0] == xs[2] && xs[1] == xs[3] && xs[0] < xs[1], "{p:?}");
        assert!(ys[0] == ys[1] && ys[2] == ys[3] && ys[0] < ys[2], "{p:?}");
        assert!(p[0].2 > 0.8, "{p:?}");
        for q in &p {
            assert!(q.0 >= 0.0 && q.1 >= 0.0 && q.0 + 236.0 * q.2 <= 480.01);
            assert!(q.1 + 160.0 * q.2 <= 480.01);
        }
        // Three on 320 x 240: the third in the middle of its row; none overlap.
        let p = places(&[(200.0, 100.0); 3], Layout::Same, (320.0, 240.0));
        for (i, a) in p.iter().enumerate() {
            for b in &p[i + 1..] {
                let apart = a.0 + 200.0 * a.2 <= b.0 + 0.01
                    || b.0 + 200.0 * b.2 <= a.0 + 0.01
                    || a.1 + 100.0 * a.2 <= b.1 + 0.01
                    || b.1 + 100.0 * b.2 <= a.1 + 0.01;
                assert!(apart, "{p:?}");
            }
        }
        // One alone fills the screen; a long bar still has them side by side.
        let one = places(&[(100.0, 100.0)], Layout::Equal, (480.0, 480.0));
        assert!((one[0].2 - 4.0).abs() < 0.01);
        let bar = places(&sizes, Layout::Equal, (1920.0, 462.0));
        assert!(bar.iter().all(|q| (q.1 - bar[0].1).abs() < 0.01));
    }

    #[test]
    fn nothing_and_odd_sizes() {
        assert!(places(&[], Layout::Equal, (1920.0, 462.0)).is_empty());
        assert!(places(&[(1.0, 1.0)], Layout::Same, (0.0, 462.0)).is_empty());
        let p = places(&[(0.0, 0.0)], Layout::Equal, (1920.0, 462.0));
        assert!(p[0].2 <= MOST_SCALE && p[0].2.is_finite());
    }

    #[test]
    fn every_choice_has_a_name() {
        for (k, n) in CHOICES {
            assert_eq!(name_of(k), n);
        }
        assert_eq!(name_of("x"), "x");
    }
}
