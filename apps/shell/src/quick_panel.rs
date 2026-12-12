//! Quick settings (replaces Windows' Win+A panel): output volume and mute, the microphone,
//! what is playing, the network, battery, tiles for the system pages, and power actions.
//!
//! Its own window and handler, like the other panels: the dock fills the [`Mailbox`] and posts
//! [`SHOW`] or [`UPDATE`] (after a change); the panel posts [`PICKED`] with a [`Pick`] code in
//! `wparam` (and the level in `lparam` for the volume) and [`CLOSED`]. Volume changes keep it
//! open; tiles and power actions close it. Restart and shut down need a second click.
//!
//! Where the main display can be asked over its cable (`crow_win32::ddc`), its brightness is a
//! slider under the volume; it is asked and told on a worker too, which posts [`BRIGHT`].
//!
//! Under the tiles is how full the batteries of the mouse, keyboard, headset and so on are,
//! where there are any (`batteries.rs`); they are asked when the panel opens.
//!
//! Some tiles are switches, as in Windows 11: the tile turns the radio (say) on or off, its
//! right edge (the arrow) opens the Settings page. The radios, the hotspot and VPNs are read
//! and switched on a worker thread (WinRT, blocking), which posts [`RADIOS`] back to the panel.
//! Which tiles there are, and in which order, is chosen in Settings (`quick.tiles`).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_peripherals::Info;
use crow_render::{Align, Canvas, Color, LayeredSurface, Rect, Renderer, TextStyle};
use crow_theme::*;
use crow_win32::msg::*;
use crow_win32::{Msg, PxRect, Win, WindowHandler, dpi};

use crate::place::Spot;

pub const SHOW: u32 = WM_APP + 70;
pub const UPDATE: u32 = WM_APP + 71;
pub const PICKED: u32 = WM_APP + 72;
pub const CLOSED: u32 = WM_APP + 73;
pub const HIDE: u32 = WM_APP + 74;
const FRAME: u32 = WM_APP + 75;
/// From the radio worker: `wparam` packs the Wi-Fi and Bluetooth states (see [`pack`]).
const RADIOS: u32 = WM_APP + 76;
/// From the brightness worker: `wparam` is the main display's, in percent and one more, or 0
/// when it doesn't answer.
const BRIGHT: u32 = WM_APP + 77;
/// The batteries were read.
const DEVICES: u32 = WM_APP + 78;
/// Width of the "more" strip on the right of a switch tile.
const MORE_W: f32 = 30.0;
/// The radios, the first of [`TILES`]: 0 Wi-Fi, 1 Bluetooth.
const RADIOS_N: usize = 2;
// The other tiles that are switches.
const NIGHT: usize = 2;
const FOCUS: usize = 3;
const AIRPLANE: usize = 9;
const HOTSPOT: usize = 10;
const VPN: usize = 11;
const MAGNIFIER: usize = 12;
const COLORS: usize = 13;

fn is_switch(tile: usize) -> bool {
    matches!(tile, 0..=FOCUS | AIRPLANE..=COLORS)
}

const W: f32 = 380.0;
const PAD: f32 = 14.0;
const RADIUS: f32 = 16.0;
const MARGIN: f32 = 20.0;
const TILE_H: f32 = 64.0;
const BRIGHT_H: f32 = 40.0;
/// The heading above the devices with a battery, a row of theirs, and how many fit.
const DEVICES_HEAD: f32 = 26.0;
const DEVICE_H: f32 = 34.0;
const DEVICE_ROWS: usize = 6;
const CONFIRM: Duration = Duration::from_secs(4);

/// What a click asks the dock to do (`wparam` of [`PICKED`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum Pick {
    Volume = 1,
    Mute = 2,
    MicMute = 3,
    PlayPause = 4,
    Next = 5,
    Previous = 6,
    /// A tile: `lparam` is its index in [`TILES`].
    Tile = 7,
    Lock = 8,
    Sleep = 9,
    Restart = 10,
    ShutDown = 11,
    /// Make output `lparam` (index in [`State::outputs`]) the default.
    Output = 12,
    /// Night light on (`lparam` 1) or off.
    NightLight = 13,
    /// The page of mice and keyboards.
    Devices = 14,
    /// "Do not disturb" on (`lparam` 1) or off.
    Quiet = 15,
    /// The color filter, on or off.
    Colors = 16,
    Magnifier = 17,
}

impl Pick {
    pub fn from_wparam(w: usize) -> Option<Self> {
        use Pick::*;
        Some(match w {
            1 => Volume,
            2 => Mute,
            3 => MicMute,
            4 => PlayPause,
            5 => Next,
            6 => Previous,
            7 => Tile,
            8 => Lock,
            9 => Sleep,
            10 => Restart,
            11 => ShutDown,
            12 => Output,
            13 => NightLight,
            14 => Devices,
            15 => Quiet,
            16 => Colors,
            17 => Magnifier,
            _ => return None,
        })
    }
}

/// Tiles: glyph, label, what they open (`crowshell:` = a CrowShell app and its arguments); in
/// the order of `crow_config::QUICK_TILES`.
pub const TILES: [(char, &str, &str); 15] = [
    ('\u{E701}', "Wi-Fi", "crowshell:crowshell-settings.exe wifi"),
    (
        '\u{E702}',
        "Bluetooth",
        "crowshell:crowshell-settings.exe bluetooth",
    ),
    (
        '\u{E706}',
        "Night light",
        "crowshell:crowshell-settings.exe nightlight",
    ),
    (
        '\u{E708}',
        "Focus",
        "crowshell:crowshell-settings.exe notifications",
    ),
    (
        '\u{E776}',
        "Accessibility",
        "crowshell:crowshell-settings.exe accessibility",
    ),
    (
        '\u{E7F4}',
        "Project",
        "crowshell:crowshell-settings.exe display",
    ),
    ('\u{F406}', "Snip", SNIP),
    ('\u{E713}', "Settings", "crowshell:crowshell-settings.exe"),
    ('\u{E8B7}', "Files", "crowshell:crowshell-files.exe"),
    (
        '\u{E709}',
        "Airplane mode",
        "crowshell:crowshell-settings.exe wifi",
    ),
    (
        '\u{E88A}',
        "Hotspot",
        "crowshell:crowshell-settings.exe network",
    ),
    ('\u{E705}', "VPN", "crowshell:crowshell-settings.exe vpn"),
    ('\u{E8A3}', "Magnifier", "crowshell:crowshell-magnifier.exe"),
    (
        '\u{E790}',
        "Color filter",
        "crowshell:crowshell-settings.exe accessibility",
    ),
    ('\u{E765}', "Keyboard", "crowshell:crowshell-osk.exe"),
];

/// The Snip tile's target: the dock's own screenshot tool.
pub const SNIP: &str = "crowshell:snip";

#[derive(Clone, Default)]
pub struct State {
    /// Night light is on.
    pub night: bool,
    /// "Do not disturb" is on.
    pub quiet: bool,
    /// The color filter is on.
    pub colors: bool,
    /// The tiles, as places in [`TILES`].
    pub tiles: Vec<usize>,
    /// Output level 0..=1 and mute; `None` without an output device.
    pub volume: Option<(f32, bool)>,
    pub output: String,
    /// Every output device: (name, is default), in the dock's order.
    pub outputs: Vec<(String, bool)>,
    /// Microphone mute; `None` without one.
    pub mic_muted: Option<bool>,
    /// (title, artist, playing)
    pub media: Option<(String, String, bool)>,
    /// (label, connected)
    pub network: (String, bool),
    /// The network's name when the connection is Wi-Fi.
    pub wifi_ssid: Option<String>,
    /// (percent, charging)
    pub battery: Option<(u8, bool)>,
    pub user: String,
}

pub struct Request {
    pub state: State,
    /// Where it opens.
    pub spot: Spot,
    pub reply_to: Win,
}

pub type Mailbox = Rc<RefCell<Option<Request>>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Slider(u32),
    /// The brightness slider.
    Bright(u32),
    Mute,
    Mic,
    Prev,
    Play,
    Next,
    Tile(usize),
    /// The main part of a switch tile: turns its radio on or off.
    Toggle(usize),
    Power(usize),
    /// The output device name: opens the device list.
    Devices,
    /// A device in the list.
    Device(usize),
    /// A device with a battery.
    Battery(usize),
}

struct Styles {
    title: TextStyle,
    small: TextStyle,
    small_r: TextStyle,
    glyph: TextStyle,
    glyph_small: TextStyle,
    tile: TextStyle,
    value: TextStyle,
}

pub struct Panel {
    mailbox: Mailbox,
    renderer: Renderer,
    st: Styles,
    surface: Option<LayeredSurface>,
    appear: crate::appear::Appear,
    state: State,
    reply_to: Option<Win>,
    rect: Option<PxRect>,
    visible: bool,
    hover: Option<Hit>,
    /// What the keyboard is on.
    focus: Option<Hit>,
    armed: Option<(usize, Instant)>,
    dragging: bool,
    /// What is dragged is the brightness.
    dragging_bright: bool,
    /// The main display's brightness in percent, as it was last known.
    bright: Option<u32>,
    dimmer: Arc<Dimmer>,
    /// Where it opened.
    spot: Option<Spot>,
    /// The output device list is shown instead of the tiles.
    picking: bool,
    frame_pending: bool,
    /// Wi-Fi and Bluetooth: `None` while unknown or when there is no such radio.
    radios: [Option<bool>; RADIOS_N],
    /// What else the worker found.
    live: Live,
    live_found: Arc<Mutex<Option<Live>>>,
    /// Whether each radio exists, once read (a missing one shows its tile dimmed).
    radio_known: bool,
    radio_busy: bool,
    /// The devices with a battery, as they were read last.
    devices: Vec<Info>,
    /// What was read and not taken yet.
    found: Arc<Mutex<Option<Vec<Info>>>>,
}

/// Tells the display its brightness on a worker, which a monitor takes a while for: only the
/// last of what was wished meanwhile.
struct Dimmer {
    wish: AtomicU32,
    busy: AtomicBool,
}

const NO_WISH: u32 = u32::MAX;

impl Default for Dimmer {
    fn default() -> Self {
        Self {
            wish: AtomicU32::new(NO_WISH),
            busy: AtomicBool::new(false),
        }
    }
}

impl Dimmer {
    fn set(self: &Arc<Self>, percent: u32) {
        self.wish.store(percent, Ordering::SeqCst);
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("quick-brightness".into())
            .spawn(move || me.work());
        if spawned.is_err() {
            self.busy.store(false, Ordering::SeqCst);
        }
    }

    fn work(&self) {
        loop {
            let percent = self.wish.swap(NO_WISH, Ordering::SeqCst);
            if percent != NO_WISH {
                if let Err(e) = crow_win32::ddc::set_main_brightness(percent) {
                    eprintln!("quick settings: brightness: {e}");
                }
                continue;
            }
            self.busy.store(false, Ordering::SeqCst);
            // Another wish that came right now is either ours or a new worker's.
            if self.wish.load(Ordering::SeqCst) == NO_WISH || self.busy.swap(true, Ordering::SeqCst)
            {
                return;
            }
        }
    }
}

fn pack_one(o: Option<bool>) -> usize {
    match o {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }
}

fn unpack_one(v: usize) -> Option<bool> {
    match v & 3 {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// What is only read where its tile is there.
#[derive(Clone, Default)]
struct Live {
    hotspot: Option<bool>,
    /// The VPN that is connected, or the only one there is; and whether it is connected.
    vpn: Option<(String, bool)>,
    /// There are VPNs.
    vpns: bool,
}

impl Live {
    /// Blocking: on the worker.
    fn read(hotspot: bool, vpn: bool) -> Self {
        let all = match vpn {
            true => crow_win32::vpn::list(),
            false => Vec::new(),
        };
        let one = match all.iter().find(|v| v.connected) {
            Some(v) => Some(v),
            None if all.len() == 1 => all.first(),
            None => None,
        };
        Self {
            hotspot: hotspot
                .then(|| crow_win32::hotspot::read().ok())
                .flatten()
                .map(|h| h.on),
            vpn: one.map(|v| (v.name.clone(), v.connected)),
            vpns: !all.is_empty(),
        }
    }
}

/// What the worker switches before it reads.
enum Switch {
    Radio(usize, bool),
    /// Every radio off (`true`), or on again.
    Airplane(bool),
    Hotspot(bool),
    Vpn(String, bool),
}

impl Switch {
    fn run(self) -> Result<(), String> {
        let said = |e: crow_win32::Error| e.message();
        match self {
            Switch::Radio(0, on) => crow_win32::wifi::set_radio(on).map_err(said),
            Switch::Radio(_, on) => crow_win32::bluetooth::set_radio(on).map_err(said),
            Switch::Airplane(on) => crow_win32::hotspot::turn_radios(!on, &[]).map_err(said),
            Switch::Hotspot(on) => crow_win32::hotspot::turn(on),
            Switch::Vpn(name, on) => {
                use crow_win32::vpn::{self, Failure};
                let r = match on {
                    true => vpn::connect(&name),
                    false => vpn::disconnect(&name),
                };
                r.map_err(|f| match f {
                    Failure::Said(s) => s,
                    Failure::Asks => "It needs a name and a password: see Settings".into(),
                })
            }
        }
    }
}

/// Wi-Fi and Bluetooth states in one `wparam`.
fn pack(r: [Option<bool>; RADIOS_N]) -> usize {
    pack_one(r[0]) | pack_one(r[1]) << 2
}

fn unpack(w: usize) -> [Option<bool>; RADIOS_N] {
    [unpack_one(w), unpack_one(w >> 2)]
}

/// Reads both radios (blocking WinRT; worker threads only).
fn read_radios() -> [Option<bool>; RADIOS_N] {
    [
        crow_win32::wifi::radio_on().ok().flatten(),
        crow_win32::bluetooth::radio_on().ok().flatten(),
    ]
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// What an arrow key goes to from the `i`th of these, `way` being its direction: the nearest
/// that lies there. (Pure; unit tested.)
fn beside(all: &[Rect], i: usize, way: (f32, f32)) -> Option<usize> {
    let here = all[i];
    // How far the way there is along one side of the two, and beside it.
    let gap = |a0: f32, a1: f32, b0: f32, b1: f32| (b0 - a1).max(a0 - b1).max(0.0);
    let far = |r: &Rect| {
        let (dx, dy) = (
            r.x + r.w / 2.0 - here.x - here.w / 2.0,
            r.y + r.h / 2.0 - here.y - here.h / 2.0,
        );
        let x = gap(here.x, here.right(), r.x, r.right());
        let y = gap(here.y, here.bottom(), r.y, r.bottom());
        let (ahead, along, off) = match way.0 != 0.0 {
            true => (dx * way.0, x, y),
            false => (dy * way.1, y, x),
        };
        // Beside each other, not only with their middles a little apart.
        let there = ahead > 1.0 && (along > 0.0 || off == 0.0) && (way.1 == 0.0 || y > 0.0);
        there.then_some(along + 4.0 * off + 0.01 * (dx.abs() + dy.abs()))
    };
    (all.iter().enumerate())
        .filter(|(k, _)| *k != i)
        .filter_map(|(k, r)| Some((k, far(r)?)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k)
}

const POWER: [(char, &str, Pick); 4] = [
    ('\u{E72E}', "Lock", Pick::Lock),
    ('\u{E708}', "Sleep", Pick::Sleep),
    ('\u{E777}', "Restart", Pick::Restart),
    ('\u{E7E8}', "Shut down", Pick::ShutDown),
];

impl Panel {
    pub fn new(mailbox: Mailbox) -> crow_render::Result<Self> {
        let r = Renderer::new()?;
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        let st = Styles {
            title: r.text_style(FONT, 13.0, S, Align::Leading)?,
            small: r.text_style(FONT, 11.0, N, Align::Leading)?,
            small_r: r.text_style(FONT, 11.0, N, Align::Trailing)?,
            glyph: r.text_style(FONT_ICONS, 16.0, N, Align::Center)?,
            glyph_small: r.text_style(FONT_ICONS, 13.0, N, Align::Center)?,
            tile: r.text_style(FONT, 11.0, S, Align::Center)?,
            value: r.text_style(FONT, 12.0, S, Align::Trailing)?,
        };
        Ok(Self {
            mailbox,
            renderer: r,
            st,
            surface: None,
            appear: Default::default(),
            state: State::default(),
            reply_to: None,
            rect: None,
            visible: false,
            hover: None,
            focus: None,
            armed: None,
            dragging: false,
            dragging_bright: false,
            bright: None,
            dimmer: Arc::default(),
            spot: None,
            picking: false,
            frame_pending: false,
            radios: [None; RADIOS_N],
            live: Live::default(),
            live_found: Arc::default(),
            radio_known: false,
            radio_busy: false,
            devices: Vec::new(),
            found: Arc::default(),
        })
    }

    // Layout (window DIPs).
    fn x0() -> f32 {
        MARGIN + PAD
    }
    fn inner_w() -> f32 {
        W - 2.0 * PAD
    }
    fn header() -> Rect {
        Rect::new(Self::x0(), MARGIN + 10.0, Self::inner_w(), 30.0)
    }
    fn volume_row() -> Rect {
        Rect::new(Self::x0(), MARGIN + 48.0, Self::inner_w(), 52.0)
    }
    fn slider() -> Rect {
        let r = Self::volume_row();
        Rect::new(r.x + 44.0, r.y + 32.0, r.w - 44.0 - 92.0, 6.0)
    }
    fn mute_button() -> Rect {
        let r = Self::volume_row();
        Rect::new(r.x, r.y + 16.0, 34.0, 34.0)
    }
    fn mic_button() -> Rect {
        let r = Self::volume_row();
        Rect::new(r.right() - 34.0, r.y + 16.0, 34.0, 34.0)
    }
    /// Room for the brightness, where it is known.
    fn extra(&self) -> f32 {
        match self.bright {
            Some(_) => BRIGHT_H,
            None => 0.0,
        }
    }
    fn bright_slider() -> Rect {
        let s = Self::slider();
        Rect::new(s.x, MARGIN + 107.0 + BRIGHT_H / 2.0 - 3.0, s.w, s.h)
    }
    fn media_row(&self) -> Option<Rect> {
        let y = MARGIN + 110.0 + self.extra();
        let row = Rect::new(Self::x0(), y, Self::inner_w(), 56.0);
        self.state.media.as_ref().map(|_| row)
    }
    fn tiles_y(&self) -> f32 {
        MARGIN
            + self.extra()
            + if self.state.media.is_some() {
                176.0
            } else {
                110.0
            }
    }
    fn devices_button() -> Rect {
        let r = Self::volume_row();
        Rect::new(r.x + 40.0, r.y - 2.0, r.w - 96.0, 20.0)
    }

    fn device_row(&self, i: usize) -> Rect {
        Rect::new(
            Self::x0(),
            self.tiles_y() + i as f32 * 42.0,
            Self::inner_w(),
            38.0,
        )
    }

    fn tile(&self, i: usize) -> Rect {
        let w = (Self::inner_w() - 2.0 * 8.0) / 3.0;
        let (row, col) = (i / 3, i % 3);
        Rect::new(
            Self::x0() + col as f32 * (w + 8.0),
            self.tiles_y() + row as f32 * (TILE_H + 8.0),
            w,
            TILE_H,
        )
    }
    fn devices_y(&self) -> f32 {
        let tiles = self.state.tiles.len().div_ceil(3) as f32 * (TILE_H + 8.0);
        let list = self.state.outputs.len() as f32 * 42.0 + 4.0;
        self.tiles_y() + if self.picking { list.max(tiles) } else { tiles } + 4.0
    }
    /// How many devices with a battery are shown.
    fn battery_count(&self) -> usize {
        match self.picking {
            true => 0,
            false => self.devices.len().min(DEVICE_ROWS),
        }
    }
    fn battery_row(&self, i: usize) -> Rect {
        let y = self.devices_y() + DEVICES_HEAD + i as f32 * (DEVICE_H + 4.0);
        Rect::new(Self::x0(), y, Self::inner_w(), DEVICE_H)
    }
    fn status_y(&self) -> f32 {
        self.devices_y()
            + match self.battery_count() {
                0 => 0.0,
                n => DEVICES_HEAD + n as f32 * (DEVICE_H + 4.0) + 2.0,
            }
    }
    fn power(&self, i: usize) -> Rect {
        let w = (Self::inner_w() - 3.0 * 6.0) / 4.0;
        Rect::new(
            Self::x0() + i as f32 * (w + 6.0),
            self.status_y() + 30.0,
            w,
            40.0,
        )
    }
    fn size(&self) -> (f32, f32) {
        (W, self.status_y() + 30.0 + 40.0 + PAD - MARGIN)
    }

    fn media_button(row: Rect, i: usize) -> Rect {
        let x = row.right() - 3.0 * 34.0 + i as f32 * 34.0 - 6.0;
        Rect::new(x, row.y + 11.0, 34.0, 34.0)
    }

    /// What the keyboard goes through, and where it is, in the order it is read.
    fn stops(&self) -> Vec<(Hit, Rect)> {
        let around = |s: Rect| Rect::new(s.x - 10.0, s.y - 10.0, s.w + 20.0, s.h + 20.0);
        let mut v = vec![
            (Hit::Devices, Self::devices_button()),
            (Hit::Mute, Self::mute_button()),
            (Hit::Slider(0), around(Self::slider())),
        ];
        if !self.picking {
            v.push((Hit::Mic, Self::mic_button()));
        }
        if self.bright.is_some() {
            v.push((Hit::Bright(0), around(Self::bright_slider())));
        }
        if self.picking {
            let all = 0..self.state.outputs.len();
            v.extend(all.map(|i| (Hit::Device(i), self.device_row(i))));
        } else {
            if let Some(m) = self.media_row() {
                let all = [Hit::Prev, Hit::Play, Hit::Next];
                v.extend((all.into_iter().enumerate()).map(|(i, h)| (h, Self::media_button(m, i))));
            }
            for (at, &i) in self.state.tiles.iter().enumerate() {
                let t = self.tile(at);
                if is_switch(i) {
                    let main = Rect::new(t.x, t.y, t.w - MORE_W, t.h);
                    v.push((Hit::Toggle(i), main));
                    v.push((Hit::Tile(i), Rect::new(main.right(), t.y, MORE_W, t.h)));
                } else {
                    v.push((Hit::Tile(i), t));
                }
            }
            let all = 0..self.battery_count();
            v.extend(all.map(|i| (Hit::Battery(i), self.battery_row(i))));
        }
        v.extend((0..POWER.len()).map(|i| (Hit::Power(i), self.power(i))));
        v
    }

    /// Tab, the arrows, Enter and Space. Whether the key was one of these.
    fn key(&mut self, win: Win, k: u16) -> bool {
        let stops = self.stops();
        let now = self.focus.and_then(|f| stops.iter().position(|s| s.0 == f));
        let last = stops.len() - 1;
        let more = match k {
            k if k == VK_RIGHT.0 => 1,
            k if k == VK_LEFT.0 => -1,
            _ => 0,
        };
        let to = match k {
            k if k == VK_TAB.0 && key_down(VK_SHIFT) => match now {
                None | Some(0) => Some(last),
                Some(i) => Some(i - 1),
            },
            k if k == VK_TAB.0 => Some(now.map_or(0, |i| if i == last { 0 } else { i + 1 })),
            k if k == VK_HOME.0 => Some(0),
            k if k == VK_END.0 => Some(last),
            // A slider moves.
            _ if more != 0 && matches!(self.focus, Some(Hit::Slider(_))) => {
                if let Some((level, _)) = self.state.volume {
                    let to = (level * 100.0).round() as i32 + 2 * more;
                    self.set_level(win, to.clamp(0, 100) as u32);
                }
                return true;
            }
            _ if more != 0 && matches!(self.focus, Some(Hit::Bright(_))) => {
                if let Some(is) = self.bright {
                    self.set_bright(win, (is as i32 + 5 * more).clamp(0, 100) as u32);
                }
                return true;
            }
            k if [VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0].contains(&k) => match now {
                None => Some(0),
                Some(i) => {
                    let way = match k {
                        k if k == VK_UP.0 => (0.0, -1.0),
                        k if k == VK_DOWN.0 => (0.0, 1.0),
                        _ => (more as f32, 0.0),
                    };
                    let all: Vec<Rect> = stops.iter().map(|s| s.1).collect();
                    beside(&all, i, way).or(Some(i))
                }
            },
            // Return and Space.
            0x0D | 0x20 => {
                let Some(hit) = self.focus else { return false };
                self.act(win, hit);
                return true;
            }
            _ => return false,
        };
        self.focus = to.map(|i| stops[i].0);
        self.hover = None;
        self.request_frame(win);
        true
    }

    fn percent_at(slider: Rect, x: f32) -> u32 {
        (((x - slider.x) / slider.w).clamp(0.0, 1.0) * 100.0).round() as u32
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let s = Self::slider();
        if Rect::new(s.x - 8.0, s.y - 12.0, s.w + 16.0, 30.0).contains(x, y) {
            return Some(Hit::Slider(
                (((x - s.x) / s.w).clamp(0.0, 1.0) * 100.0).round() as u32,
            ));
        }
        let s = Self::bright_slider();
        if self.bright.is_some()
            && Rect::new(s.x - 8.0, s.y - 12.0, s.w + 16.0, 30.0).contains(x, y)
        {
            return Some(Hit::Bright(Self::percent_at(s, x)));
        }
        if Self::mute_button().contains(x, y) {
            return Some(Hit::Mute);
        }
        if Self::devices_button().contains(x, y) {
            return Some(Hit::Devices);
        }
        if self.picking {
            if let Some(i) =
                (0..self.state.outputs.len()).find(|&i| self.device_row(i).contains(x, y))
            {
                return Some(Hit::Device(i));
            }
            return (0..POWER.len())
                .find(|&i| self.power(i).contains(x, y))
                .map(Hit::Power);
        }
        if Self::mic_button().contains(x, y) {
            return Some(Hit::Mic);
        }
        if let Some(m) = self.media_row() {
            for (i, h) in [Hit::Prev, Hit::Play, Hit::Next].into_iter().enumerate() {
                if Self::media_button(m, i).contains(x, y) {
                    return Some(h);
                }
            }
        }
        let at = (0..self.state.tiles.len()).find(|&i| self.tile(i).contains(x, y));
        if let Some((at, &i)) = at.and_then(|at| Some((at, self.state.tiles.get(at)?))) {
            let t = self.tile(at);
            if is_switch(i) && x < t.right() - MORE_W {
                return Some(Hit::Toggle(i));
            }
            return Some(Hit::Tile(i));
        }
        if let Some(i) = (0..self.battery_count()).find(|&i| self.battery_row(i).contains(x, y)) {
            return Some(Hit::Battery(i));
        }
        (0..POWER.len())
            .find(|&i| self.power(i).contains(x, y))
            .map(Hit::Power)
    }

    /// Whether a tile is there.
    fn has(&self, tile: usize) -> bool {
        self.state.tiles.contains(&tile)
    }

    /// Whether a switch is on; `None` where it is not known or there is nothing to switch.
    fn is_on(&self, tile: usize) -> Option<bool> {
        match tile {
            0..RADIOS_N => self.radios[tile],
            NIGHT => Some(self.state.night),
            FOCUS => Some(self.state.quiet),
            AIRPLANE if self.radios.iter().all(Option::is_none) => None,
            AIRPLANE => Some(!self.radios.contains(&Some(true))),
            HOTSPOT => self.live.hotspot,
            VPN => self
                .live
                .vpns
                .then(|| self.live.vpn.as_ref().is_some_and(|v| v.1)),
            MAGNIFIER => Some(crow_win32::magnify::running()),
            COLORS => Some(self.state.colors),
            _ => None,
        }
    }

    /// Switches one: shown at once, and confirmed or undone by what the worker finds.
    fn switch(&mut self, win: Win, tile: usize) {
        let Some(on) = self.is_on(tile) else { return };
        let to = !on;
        let work = match tile {
            NIGHT => {
                self.state.night = to;
                self.pick(Pick::NightLight, isize::from(to));
                None
            }
            FOCUS => {
                self.state.quiet = to;
                self.pick(Pick::Quiet, isize::from(to));
                None
            }
            COLORS => {
                self.state.colors = to;
                self.pick(Pick::Colors, 0);
                None
            }
            MAGNIFIER => {
                self.pick(Pick::Magnifier, 0);
                None
            }
            _ if self.radio_busy => None,
            0..RADIOS_N => {
                self.radios[tile] = Some(to);
                Some(Switch::Radio(tile, to))
            }
            AIRPLANE => {
                for r in self.radios.iter_mut().flatten() {
                    *r = !to;
                }
                Some(Switch::Airplane(to))
            }
            HOTSPOT => {
                self.live.hotspot = Some(to);
                Some(Switch::Hotspot(to))
            }
            _ => match &mut self.live.vpn {
                Some((name, is)) => {
                    *is = to;
                    Some(Switch::Vpn(name.clone(), to))
                }
                // Several: which one is for the page.
                None => {
                    self.hide(win);
                    self.pick(Pick::Tile, VPN as isize);
                    return;
                }
            },
        };
        if let Some(w) = work {
            self.radio_work(win, Some(w));
        }
        self.request_frame(win);
    }

    /// Reads the radios and so on with a worker, which switches one of them first.
    fn radio_work(&mut self, win: Win, switch: Option<Switch>) {
        if self.radio_busy {
            return;
        }
        self.radio_busy = true;
        let (hotspot, vpn) = (self.has(HOTSPOT), self.has(VPN));
        let found = self.live_found.clone();
        let spawned = std::thread::Builder::new()
            .name("quick-radios".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                if let Some(Err(e)) = switch.map(Switch::run) {
                    eprintln!("quick settings: {e}");
                }
                if (hotspot || vpn)
                    && let Ok(mut f) = found.lock()
                {
                    *f = Some(Live::read(hotspot, vpn));
                }
                win.post(RADIOS, pack(read_radios()), 0);
            });
        if spawned.is_err() {
            self.radio_busy = false;
        }
    }

    /// Asks how full the batteries are.
    fn ask_batteries(&self, win: Win) {
        let found = self.found.clone();
        crate::batteries::ask(move |all| {
            if let Ok(mut f) = found.lock() {
                *f = Some(all);
            }
            win.post(DEVICES, 0, 0);
        });
    }

    /// Asks the display how bright it is.
    fn ask_brightness(&self, win: Win) {
        let spawned = std::thread::Builder::new()
            .name("quick-brightness".into())
            .spawn(move || {
                let is = crow_win32::ddc::main_brightness();
                win.post(BRIGHT, is.map_or(0, |p| p as usize + 1), 0);
            });
        if let Err(e) = spawned {
            eprintln!("quick settings: brightness: {e}");
        }
    }

    fn set_bright(&mut self, win: Win, percent: u32) {
        if self.bright != Some(percent) {
            self.bright = Some(percent);
            self.dimmer.set(percent);
            self.request_frame(win);
        }
    }

    fn request_frame(&mut self, win: Win) {
        if self.visible && !self.frame_pending {
            self.frame_pending = true;
            win.post(FRAME, 0, 0);
        }
    }

    fn take(&mut self) -> Option<Spot> {
        let req = self.mailbox.borrow_mut().take()?;
        self.state = req.state;
        self.reply_to = Some(req.reply_to);
        Some(req.spot)
    }

    fn place(&mut self, win: Win, at: Spot) {
        self.spot = Some(at);
        let (pw, ph) = self.size();
        let d = at.fit(win, pw, ph);
        let w = dpi::to_px(pw + 2.0 * MARGIN, d);
        let h = dpi::to_px(ph + 2.0 * MARGIN, d);
        self.rect = Some(at.window(w, h, dpi::to_px(MARGIN, d)));
    }

    fn show(&mut self, win: Win) {
        let Some(at) = self.take() else { return };
        self.place(win, at);
        self.visible = true;
        self.hover = None;
        self.focus = None;
        self.armed = None;
        self.picking = false;
        self.radio_work(win, None);
        self.ask_brightness(win);
        self.ask_batteries(win);
        self.appear.begin(win, at.edge);
        self.render(win);
        if !win.show_and_activate() {
            eprintln!("quick settings: activation refused");
        }
    }

    fn update(&mut self, win: Win) {
        let Some(at) = self.take() else { return };
        if self.visible {
            self.place(win, at);
            self.request_frame(win);
        }
    }

    fn hide(&mut self, win: Win) {
        self.appear.stop(win);
        if self.visible {
            self.visible = false;
            self.dragging = false;
            win.set_visible(false);
            if let Some(s) = self.surface.take() {
                s.put_away();
            }
            if let Some(to) = self.reply_to {
                to.post(CLOSED, 0, 0);
            }
        }
    }

    fn pick(&self, p: Pick, value: isize) {
        if let Some(to) = self.reply_to {
            to.post(PICKED, p as usize, value);
        }
    }

    fn render(&mut self, win: Win) {
        self.frame_pending = false;
        let (Some(rect), true) = (self.rect, self.visible) else {
            return;
        };
        let mut surface = self
            .surface
            .take()
            .unwrap_or_else(|| LayeredSurface::new(win));
        let (alpha, dy) = self.appear.state(win.dpi());
        surface.set_presentation(alpha, dy);
        let r = surface.draw(&self.renderer, rect, win.dpi(), |c| self.draw(c));
        self.surface = Some(surface);
        if let Err(e) = r {
            eprintln!("quick settings draw failed: {e}");
        }
    }

    pub fn draw(&self, c: &mut Canvas<'_>) {
        let (pw, ph) = self.size();
        let p = Rect::new(MARGIN, MARGIN, pw, ph);
        c.shadow(p, RADIUS, 6.0, 20.0, Color::rgba(0, 0, 0, 0.45));
        c.panel(p, RADIUS, MENU);
        c.fill_round_rect_vgradient(
            Rect::new(p.x + 1.0, p.y + 1.0, p.w - 2.0, 40.0),
            RADIUS - 1.0,
            HIGHLIGHT,
            HIGHLIGHT.with_alpha(0.0),
        );
        c.stroke_round_rect(p.inset(0.5, 0.5), RADIUS - 0.5, BORDER, 1.0);
        let s = &self.state;

        // Header: user and battery.
        let h = Self::header();
        c.text(&utf16(&format!("Hi, {}", s.user)), &self.st.title, h, TEXT);
        let mut right = if s.network.1 {
            s.network.0.clone()
        } else {
            "Offline".to_string()
        };
        if let Some((pct, charging)) = s.battery {
            right.push_str(&format!(
                "  \u{00B7}  {}{pct}%",
                if charging { "\u{26A1} " } else { "" }
            ));
        }
        c.text(&utf16(&right), &self.st.small_r, h, MUTED);

        // Volume.
        let vr = Self::volume_row();
        let db = Self::devices_button();
        if self.hover == Some(Hit::Devices) || self.picking {
            c.fill_round_rect(db, 6.0, CARD_HOVER);
        }
        c.text(
            &utf16(&format!("{}  \u{203A}", s.output)),
            &self.st.small,
            Rect::new(db.x + 4.0, db.y, db.w - 8.0, db.h),
            if self.picking { TEXT } else { MUTED },
        );
        let m = Self::mute_button();
        if self.hover == Some(Hit::Mute) {
            c.fill_round_rect(m, 8.0, CARD_HOVER);
        }
        let (level, muted) = s.volume.unwrap_or((0.0, true));
        let g = if s.volume.is_none() || muted {
            "\u{E74F}"
        } else {
            "\u{E767}"
        };
        c.text(&utf16(g), &self.st.glyph, m, if muted { RED } else { TEXT });
        let sl = Self::slider();
        c.fill_round_rect(sl, 3.0, BORDER);
        let color = if muted { FAINT } else { ACCENT };
        c.fill_round_rect(Rect::new(sl.x, sl.y, sl.w * level, sl.h), 3.0, color);
        c.fill_ellipse(sl.x + sl.w * level, sl.y + 3.0, 8.0, 8.0, TEXT);
        c.text(
            &utf16(&format!("{:.0}", level * 100.0)),
            &self.st.value,
            Rect::new(sl.right() + 4.0, vr.y + 22.0, 36.0, 26.0),
            TEXT,
        );
        let mic = Self::mic_button();
        if self.hover == Some(Hit::Mic) {
            c.fill_round_rect(mic, 8.0, CARD_HOVER);
        }
        let (mg, mc) = match s.mic_muted {
            Some(true) => ("\u{F781}", RED),
            Some(false) => ("\u{E720}", TEXT),
            None => ("\u{F781}", FAINT),
        };
        c.text(&utf16(mg), &self.st.glyph, mic, mc);

        // The display's brightness.
        if let Some(percent) = self.bright {
            let sl = Self::bright_slider();
            let mid = sl.y + sl.h / 2.0;
            let glyph = Rect::new(m.x, mid - 17.0, m.w, 34.0);
            c.text(&utf16("\u{E706}"), &self.st.glyph, glyph, TEXT);
            let level = percent as f32 / 100.0;
            c.fill_round_rect(sl, 3.0, BORDER);
            c.fill_round_rect(Rect::new(sl.x, sl.y, sl.w * level, sl.h), 3.0, ACCENT);
            c.fill_ellipse(sl.x + sl.w * level, mid, 8.0, 8.0, TEXT);
            c.text(
                &utf16(&percent.to_string()),
                &self.st.value,
                Rect::new(sl.right() + 4.0, mid - 13.0, 36.0, 26.0),
                TEXT,
            );
        }

        // Media.
        if let (Some(mr), Some((title, artist, playing))) = (self.media_row(), &s.media) {
            c.fill_round_rect(mr, 12.0, CARD);
            let tw = mr.w - 3.0 * 34.0 - 24.0;
            c.text(
                &utf16(title),
                &self.st.title,
                Rect::new(mr.x + 12.0, mr.y + 8.0, tw, 20.0),
                TEXT,
            );
            c.text(
                &utf16(artist),
                &self.st.small,
                Rect::new(mr.x + 12.0, mr.y + 29.0, tw, 18.0),
                MUTED,
            );
            let glyphs = [
                "\u{E892}",
                if *playing { "\u{E769}" } else { "\u{E768}" },
                "\u{E893}",
            ];
            for (i, (g, hit)) in glyphs
                .iter()
                .zip([Hit::Prev, Hit::Play, Hit::Next])
                .enumerate()
            {
                let b = Self::media_button(mr, i);
                if self.hover == Some(hit) {
                    c.fill_round_rect(b, 8.0, CARD_HOVER);
                }
                c.text(&utf16(g), &self.st.glyph_small, b, TEXT);
            }
        }

        // Output devices (instead of the tiles while picking).
        if self.picking {
            for (i, (name, default)) in s.outputs.iter().enumerate() {
                let r = self.device_row(i);
                let hover = self.hover == Some(Hit::Device(i));
                c.fill_round_rect(r, 10.0, if hover { CARD_HOVER } else { CARD });
                c.text(
                    &utf16("\u{E767}"),
                    &self.st.glyph_small,
                    Rect::new(r.x + 8.0, r.y, 24.0, r.h),
                    if *default { ACCENT } else { MUTED },
                );
                c.text(
                    &utf16(name),
                    &self.st.title,
                    Rect::new(r.x + 38.0, r.y, r.w - 80.0, r.h),
                    TEXT,
                );
                if *default {
                    c.text(
                        &utf16("\u{E73E}"),
                        &self.st.glyph_small,
                        Rect::new(r.right() - 34.0, r.y, 24.0, r.h),
                        ACCENT,
                    );
                }
            }
        }

        // Tiles.
        for (at, &i) in self.state.tiles.iter().enumerate() {
            let Some((g, label, _)) = TILES.get(i).filter(|_| !self.picking) else {
                continue;
            };
            let t = self.tile(at);
            if is_switch(i) {
                self.draw_switch(c, i, t, *g, label);
                continue;
            }
            let hover = self.hover == Some(Hit::Tile(i));
            c.fill_round_rect(t, 12.0, if hover { CARD_HOVER } else { CARD });
            c.text(
                &utf16(&g.to_string()),
                &self.st.glyph,
                Rect::new(t.x, t.y + 8.0, t.w, 24.0),
                TEXT,
            );
            c.text(
                &utf16(label),
                &self.st.tile,
                Rect::new(t.x + 4.0, t.y + 36.0, t.w - 8.0, 20.0),
                TEXT,
            );
        }

        self.draw_batteries(c);

        // Power.
        let y = self.status_y();
        c.text(
            &utf16("Power"),
            &self.st.small,
            Rect::new(Self::x0(), y, 200.0, 26.0),
            MUTED,
        );
        for (i, (g, label, _)) in POWER.iter().enumerate() {
            let r = self.power(i);
            let armed = self
                .armed
                .is_some_and(|(k, t)| k == i && t.elapsed() < CONFIRM);
            let bg = if armed {
                Color::rgba(255, 69, 58, 0.35)
            } else if self.hover == Some(Hit::Power(i)) {
                CARD_HOVER
            } else {
                CARD
            };
            c.fill_round_rect(r, 10.0, bg);
            if armed {
                c.text(&utf16("Again"), &self.st.tile, r, RED);
            } else {
                c.text(
                    &utf16(&g.to_string()),
                    &self.st.glyph_small,
                    Rect::new(r.x + 4.0, r.y, 22.0, r.h),
                    TEXT,
                );
                c.text(
                    &utf16(label),
                    &self.st.tile,
                    Rect::new(r.x + 22.0, r.y, r.w - 24.0, r.h),
                    TEXT,
                );
            }
        }
        let on = self.stops().into_iter().find(|s| Some(s.0) == self.focus);
        if let Some((_, r)) = on {
            c.stroke_round_rect(r.inset(-1.0, -1.0), 11.0, TEXT, 2.0);
        }
    }

    /// The devices with a battery.
    fn draw_batteries(&self, c: &mut Canvas<'_>) {
        let n = self.battery_count();
        if n == 0 {
            return;
        }
        let head = Rect::new(Self::x0(), self.devices_y(), 200.0, DEVICES_HEAD);
        c.text(&utf16("Devices"), &self.st.small, head, MUTED);
        for (i, d) in self.devices.iter().enumerate().take(n) {
            let Some(b) = d.battery else { continue };
            let r = self.battery_row(i);
            let hover = self.hover == Some(Hit::Battery(i));
            c.fill_round_rect(r, 10.0, if hover { CARD_HOVER } else { CARD });
            let glyph = Rect::new(r.x + 8.0, r.y, 24.0, r.h);
            let icon = utf16(crate::batteries::glyph(d.kind));
            c.text(&icon, &self.st.glyph_small, glyph, TEXT);
            let color = match (b.charging, crate::batteries::low(d)) {
                (true, _) => GREEN,
                (_, 2) => RED,
                (_, 1) => AMBER,
                _ => TEXT,
            };
            let about = if b.roughly { "~" } else { "" };
            let percent = Rect::new(r.right() - 62.0, r.y, 50.0, r.h);
            let text = format!("{about}{}%", b.percent);
            c.text(&utf16(&text), &self.st.value, percent, color);
            let bar = Rect::new(r.right() - 116.0, r.y + r.h / 2.0 - 2.0, 48.0, 4.0);
            c.fill_round_rect(bar, 2.0, BORDER);
            let full = (bar.w * f32::from(b.percent) / 100.0).max(4.0);
            c.fill_round_rect(Rect::new(bar.x, bar.y, full, bar.h), 2.0, color);
            if b.charging {
                let bolt = Rect::new(bar.x - 22.0, r.y, 18.0, r.h);
                c.text(&utf16("\u{E945}"), &self.st.glyph_small, bolt, GREEN);
            }
            let name = Rect::new(r.x + 38.0, r.y, bar.x - r.x - 64.0, r.h);
            c.text(&utf16(&d.name), &self.st.title, name, TEXT);
        }
    }

    /// A Wi-Fi or Bluetooth tile: accent when on, dimmed when the radio is missing, with the
    /// "more" strip on the right.
    fn draw_switch(&self, c: &mut Canvas<'_>, i: usize, t: Rect, glyph: char, label: &str) {
        let on = self.is_on(i);
        let hover_main = self.hover == Some(Hit::Toggle(i));
        let hover_more = self.hover == Some(Hit::Tile(i));
        let missing = self.radio_known && on.is_none();
        let bg = match on {
            Some(true) => ACCENT.with_alpha(if hover_main { 0.92 } else { 0.78 }),
            _ if hover_main => CARD_HOVER,
            _ => CARD,
        };
        c.fill_round_rect(t, 12.0, bg);
        let more = Rect::new(t.right() - MORE_W, t.y, MORE_W, t.h);
        if hover_more {
            c.fill_round_rect(more, 12.0, Color::rgba(255, 255, 255, 0.10));
        }
        c.fill_rect(
            Rect::new(more.x, t.y + 14.0, 1.0, t.h - 28.0),
            Color::rgba(255, 255, 255, 0.14),
        );
        c.text(&utf16("\u{E76C}"), &self.st.glyph_small, more, TEXT);
        let main = Rect::new(t.x, t.y, t.w - MORE_W, t.h);
        let fg = if missing { FAINT } else { TEXT };
        c.text(
            &utf16(&glyph.to_string()),
            &self.st.glyph,
            Rect::new(main.x, main.y + 8.0, main.w, 24.0),
            fg,
        );
        let text = match (i, on) {
            (0, Some(true)) => self.state.wifi_ssid.clone().unwrap_or_else(|| label.into()),
            (VPN, Some(true)) => match &self.live.vpn {
                Some((name, _)) => name.clone(),
                None => label.into(),
            },
            _ if missing => format!("No {label}"),
            _ => label.to_string(),
        };
        c.text(
            &utf16(&text),
            &self.st.tile,
            Rect::new(main.x + 4.0, main.y + 36.0, main.w - 6.0, 20.0),
            fg,
        );
    }

    fn point(&self, win: Win, m: &Msg) -> (f32, f32) {
        let (x, y) = m.point();
        let d = win.dpi();
        (dpi::to_dips(x, d), dpi::to_dips(y, d))
    }

    /// A click on something, or Enter.
    fn act(&mut self, win: Win, hit: Hit) {
        match hit {
            Hit::Mute => self.pick(Pick::Mute, 0),
            Hit::Devices => {
                self.picking = !self.picking;
                self.hover = None;
                // The height changes: the dock places the panel again with fresh data.
                self.pick(Pick::Output, -1);
            }
            Hit::Device(i) => {
                self.picking = false;
                self.pick(Pick::Output, i as isize);
            }
            Hit::Mic => self.pick(Pick::MicMute, 0),
            Hit::Play => self.pick(Pick::PlayPause, 0),
            Hit::Next => self.pick(Pick::Next, 0),
            Hit::Prev => self.pick(Pick::Previous, 0),
            Hit::Tile(i) => {
                self.hide(win);
                self.pick(Pick::Tile, i as isize);
            }
            Hit::Battery(_) => {
                self.hide(win);
                self.pick(Pick::Devices, 0);
            }
            Hit::Toggle(i) => self.switch(win, i),
            Hit::Power(i) => {
                let needs_confirm = matches!(POWER[i].2, Pick::Restart | Pick::ShutDown);
                let armed = self
                    .armed
                    .is_some_and(|(k, t)| k == i && t.elapsed() < CONFIRM);
                if needs_confirm && !armed {
                    self.armed = Some((i, Instant::now()));
                    self.request_frame(win);
                } else {
                    self.hide(win);
                    self.pick(POWER[i].2, 0);
                }
            }
            Hit::Slider(_) | Hit::Bright(_) => {}
        }
    }

    fn set_level(&mut self, win: Win, pct: u32) {
        if let Some(v) = self.state.volume.as_mut() {
            v.0 = pct as f32 / 100.0;
            self.pick(Pick::Volume, pct as isize);
            self.request_frame(win);
        }
    }
}

impl WindowHandler for Panel {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // Alt+F4 while it has the keyboard, or a program closing it: as Esc does.
            _ if m.is_close() => {
                self.hide(win);
                Some(0)
            }
            SHOW => {
                self.show(win);
                Some(0)
            }
            UPDATE => {
                self.update(win);
                Some(0)
            }
            HIDE => {
                self.hide(win);
                Some(0)
            }
            FRAME => {
                self.render(win);
                Some(0)
            }
            RADIOS => {
                self.radios = unpack(m.wparam);
                if let Some(l) = self.live_found.lock().ok().and_then(|mut f| f.take()) {
                    self.live = l;
                }
                self.radio_known = true;
                self.radio_busy = false;
                self.request_frame(win);
                Some(0)
            }
            BRIGHT => {
                let is = m.wparam.checked_sub(1).map(|p| p as u32);
                let grows = is.is_some() != self.bright.is_some();
                self.bright = is;
                if let (true, true, Some(at)) = (grows, self.visible, self.spot) {
                    self.place(win, at);
                }
                self.request_frame(win);
                Some(0)
            }
            DEVICES => {
                let found = self.found.lock().ok().and_then(|mut f| f.take());
                if let Some(all) = found {
                    let grows = all.len() != self.devices.len();
                    self.devices = all;
                    if let (true, true, Some(at)) = (grows, self.visible, self.spot) {
                        self.place(win, at);
                    }
                    self.request_frame(win);
                }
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
                if (m.wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    self.hide(win);
                }
                None
            }
            WM_KEYDOWN if m.vkey() == VK_ESCAPE.0 => {
                self.hide(win);
                Some(0)
            }
            // Held down, a key that clicks would confirm what it just asked.
            WM_KEYDOWN if m.repeated() && [0x0D, 0x20].contains(&m.vkey()) => Some(0),
            WM_KEYDOWN => self.key(win, m.vkey()).then_some(0),
            WM_MOUSEWHEEL => {
                if let (Some(Hit::Bright(_)), Some(now)) = (self.hover, self.bright) {
                    let step = m.wheel_delta() as f32 / 120.0 * 5.0;
                    let to = (now as f32 + step).round().clamp(0.0, 100.0) as u32;
                    self.set_bright(win, to);
                } else if let Some((level, _)) = self.state.volume {
                    let step = m.wheel_delta() as f32 / 120.0 * 2.0;
                    let pct = (level * 100.0 + step).round().clamp(0.0, 100.0) as u32;
                    self.set_level(win, pct);
                }
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.point(win, &m);
                match self.hit(x, y) {
                    Some(Hit::Slider(pct)) => {
                        (self.dragging, self.dragging_bright) = (true, false);
                        self.set_level(win, pct);
                    }
                    Some(Hit::Bright(pct)) => {
                        (self.dragging, self.dragging_bright) = (true, true);
                        self.set_bright(win, pct);
                    }
                    _ => {}
                }
                Some(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = self.point(win, &m);
                if self.dragging && m.wparam & 1 != 0 {
                    if self.dragging_bright {
                        self.set_bright(win, Self::percent_at(Self::bright_slider(), x));
                    } else {
                        self.set_level(win, Self::percent_at(Self::slider(), x));
                    }
                    return Some(0);
                }
                let h = self.hit(x, y);
                if h != self.hover {
                    self.hover = h;
                    self.focus = None;
                    self.request_frame(win);
                }
                Some(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = self.point(win, &m);
                if self.dragging {
                    self.dragging = false;
                    return Some(0);
                }
                let (pw, ph) = self.size();
                match self.hit(x, y) {
                    Some(hit) => self.act(win, hit),
                    None if !Rect::new(MARGIN, MARGIN, pw, ph).contains(x, y) => self.hide(win),
                    None => {}
                }
                Some(0)
            }
            _ => None,
        }
    }
}

/// Renders the panel with a sample state, for design review.
pub fn snapshot(path: &str, state: State) -> crow_win32::Result<()> {
    let mut p = Panel::new(Default::default())?;
    p.state = state;
    // CROWSHELL_SNAPSHOT_TILES=1: every tile there is.
    if std::env::var_os("CROWSHELL_SNAPSHOT_TILES").is_some() {
        p.state.tiles = (0..TILES.len()).collect();
        p.live.hotspot = Some(false);
        (p.live.vpn, p.live.vpns) = (Some(("Office".into(), true)), true);
    }
    p.devices = crow_peripherals::batteries::read();
    // Made-up devices.
    if std::env::var_os("CROWSHELL_SNAPSHOT_BATTERIES").is_some() {
        p.devices = crow_peripherals::batteries::parse(
            "0\t82\t0\t0\tPRO X2 SUPERSTRIKE\n1\t64\t0\t1\tMCHOSE Mix 87-III\n\
             2\t12\t0\t0\tHeadphones\n3\t5\t1\t0\tXbox controller\n",
        );
    }
    p.hover = Some(Hit::Tile(4));
    // CROWSHELL_SNAPSHOT_HOVER=keys: the keyboard is on a tile.
    if std::env::var("CROWSHELL_SNAPSHOT_HOVER").is_ok_and(|v| v == "keys") {
        p.focus = Some(Hit::Toggle(1));
    }
    p.bright = crow_win32::ddc::main_brightness();
    {
        let _com = crow_win32::com::init_mta();
        p.radios = read_radios();
        p.radio_known = true;
    }
    let d = std::env::var("CROWSHELL_SNAPSHOT_DPI")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(dpi::system_dpi);
    let (pw, ph) = p.size();
    let (w, h) = (
        dpi::to_px(pw + 2.0 * MARGIN, d) as u32,
        dpi::to_px(ph + 2.0 * MARGIN, d) as u32,
    );
    p.renderer.snapshot(w, h, d, path, |c| {
        let (cw, ch) = c.size();
        c.fill_rect(Rect::new(0.0, 0.0, cw, ch), Color::rgba(70, 90, 120, 1.0));
        p.draw(c);
    })?;
    println!("quick settings snapshot {path}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tiles_are_those_of_the_settings() {
        for (t, (_, label)) in TILES.iter().zip(crow_config::QUICK_TILES) {
            assert_eq!(t.1, label);
        }
        assert_eq!(TILES.len(), crow_config::QUICK_TILES.len());
        assert_eq!((TILES[NIGHT].1, TILES[FOCUS].1), ("Night light", "Focus"));
        assert_eq!((TILES[VPN].1, TILES[COLORS].1), ("VPN", "Color filter"));
        assert!(is_switch(0) && !is_switch(4) && is_switch(MAGNIFIER) && !is_switch(14));
    }

    #[test]
    fn arrows_go_where_they_point() {
        // Two rows of three, the first with a wide one, and a row of two.
        let all = [
            Rect::new(0.0, 0.0, 100.0, 40.0),
            Rect::new(110.0, 0.0, 30.0, 40.0),
            Rect::new(150.0, 0.0, 100.0, 40.0),
            Rect::new(0.0, 50.0, 100.0, 40.0),
            Rect::new(110.0, 50.0, 30.0, 40.0),
            Rect::new(150.0, 50.0, 100.0, 40.0),
            Rect::new(0.0, 100.0, 120.0, 40.0),
            Rect::new(130.0, 100.0, 120.0, 40.0),
        ];
        let (right, left) = ((1.0, 0.0), (-1.0, 0.0));
        let (down, up) = ((0.0, 1.0), (0.0, -1.0));
        assert_eq!(beside(&all, 0, right), Some(1));
        assert_eq!(beside(&all, 1, right), Some(2));
        assert_eq!(beside(&all, 2, right), None);
        assert_eq!(beside(&all, 5, left), Some(4));
        assert_eq!(beside(&all, 2, down), Some(5));
        assert_eq!(beside(&all, 5, down), Some(7));
        assert_eq!(beside(&all, 6, up), Some(3));
        assert_eq!((beside(&all, 0, up), beside(&all, 7, down)), (None, None));
    }

    #[test]
    fn the_keyboard_gets_everywhere() {
        let mut p = Panel::new(Default::default()).unwrap();
        p.state.tiles = (0..TILES.len()).collect();
        p.state.media = Some(("a".into(), "b".into(), true));
        p.state.outputs = vec![("x".into(), true), ("y".into(), false)];
        p.bright = Some(50);
        for picking in [false, true] {
            p.picking = picking;
            let stops = p.stops();
            let all: Vec<Rect> = stops.iter().map(|s| s.1).collect();
            // Its place is where a click does the same.
            for (hit, r) in &stops {
                let at = p.hit(r.x + r.w / 2.0, r.y + r.h / 2.0);
                let same = match (hit, at) {
                    (Hit::Slider(_), Some(Hit::Slider(_))) => true,
                    (Hit::Bright(_), Some(Hit::Bright(_))) => true,
                    (h, at) => Some(*h) == at,
                };
                assert!(same, "{hit:?} {at:?}");
            }
            // And the arrows alone reach all of it.
            let mut seen = vec![0];
            let mut next = vec![0];
            while let Some(i) = next.pop() {
                for way in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                    if let Some(k) = beside(&all, i, way)
                        && !seen.contains(&k)
                    {
                        seen.push(k);
                        next.push(k);
                    }
                }
            }
            let missed: Vec<_> = (0..all.len()).filter(|i| !seen.contains(i)).collect();
            assert!(missed.is_empty(), "{missed:?} of {stops:?}");
        }
    }

    #[test]
    fn radio_states_round_trip() {
        for a in [None, Some(false), Some(true)] {
            for b in [None, Some(false), Some(true)] {
                assert_eq!(unpack(pack([a, b])), [a, b]);
            }
        }
    }
}
