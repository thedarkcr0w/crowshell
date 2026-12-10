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
//! The Wi-Fi and Bluetooth tiles are switches, as in Windows 11: the tile turns the radio on
//! or off, its right edge (the arrow) opens the Settings page. The radios are read and switched on
//! a worker thread (WinRT, blocking), which posts [`RADIOS`] back to the panel.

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
/// Tiles that are switches: 0 Wi-Fi, 1 Bluetooth, 2 Night light.
const SWITCHES: usize = 3;
const NIGHT: usize = 2;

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
            _ => return None,
        })
    }
}

/// Tiles: glyph, label, what they open (`crowshell:` = a CrowShell app and its arguments).
pub const TILES: [(char, &str, &str); 9] = [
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
];

/// The Snip tile's target: the dock's own screenshot tool.
pub const SNIP: &str = "crowshell:snip";

#[derive(Clone, Default)]
pub struct State {
    /// Night light is on.
    pub night: bool,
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
    radios: [Option<bool>; NIGHT],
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

/// Wi-Fi and Bluetooth states in one `wparam`.
fn pack(r: [Option<bool>; NIGHT]) -> usize {
    pack_one(r[0]) | pack_one(r[1]) << 2
}

fn unpack(w: usize) -> [Option<bool>; NIGHT] {
    [unpack_one(w), unpack_one(w >> 2)]
}

/// Reads both radios (blocking WinRT; worker threads only).
fn read_radios() -> [Option<bool>; NIGHT] {
    [
        crow_win32::wifi::radio_on().ok().flatten(),
        crow_win32::bluetooth::radio_on().ok().flatten(),
    ]
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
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
            armed: None,
            dragging: false,
            dragging_bright: false,
            bright: None,
            dimmer: Arc::default(),
            spot: None,
            picking: false,
            frame_pending: false,
            radios: [None; NIGHT],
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
        let tiles = 3.0 * (TILE_H + 8.0);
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
            let b = |i: f32| Rect::new(m.right() - 3.0 * 34.0 + i * 34.0, m.y + 11.0, 34.0, 34.0);
            if b(0.0).contains(x, y) {
                return Some(Hit::Prev);
            }
            if b(1.0).contains(x, y) {
                return Some(Hit::Play);
            }
            if b(2.0).contains(x, y) {
                return Some(Hit::Next);
            }
        }
        if let Some(i) = (0..TILES.len()).find(|&i| self.tile(i).contains(x, y)) {
            let t = self.tile(i);
            if i < SWITCHES && x < t.right() - MORE_W {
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

    /// Reads the radios on a worker, or switches radio `toggle` to `to` first.
    fn radio_work(&mut self, win: Win, toggle: Option<(usize, bool)>) {
        if self.radio_busy {
            return;
        }
        self.radio_busy = true;
        let spawned = std::thread::Builder::new()
            .name("quick-radios".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                if let Some((i, on)) = toggle {
                    let r = if i == 0 {
                        crow_win32::wifi::set_radio(on)
                    } else {
                        crow_win32::bluetooth::set_radio(on)
                    };
                    if let Err(e) = r {
                        eprintln!("quick settings: radio {i}: {e}");
                    }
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
        let d = win.dpi();
        let (pw, ph) = self.size();
        let w = dpi::to_px(pw + 2.0 * MARGIN, d);
        let h = dpi::to_px(ph + 2.0 * MARGIN, d);
        self.rect = Some(at.window(w, h, dpi::to_px(MARGIN, d)));
    }

    fn show(&mut self, win: Win) {
        let Some(at) = self.take() else { return };
        self.place(win, at);
        self.visible = true;
        self.hover = None;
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
                let b = Rect::new(
                    mr.right() - 3.0 * 34.0 + i as f32 * 34.0 - 6.0,
                    mr.y + 11.0,
                    34.0,
                    34.0,
                );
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
        for (i, (g, label, _)) in TILES.iter().enumerate().filter(|_| !self.picking) {
            let t = self.tile(i);
            if i < SWITCHES {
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
        let on = match i {
            NIGHT => Some(self.state.night),
            _ => self.radios[i],
        };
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
                    Some(Hit::Mute) => self.pick(Pick::Mute, 0),
                    Some(Hit::Devices) => {
                        self.picking = !self.picking;
                        self.hover = None;
                        // The height changes: the dock places the panel again with fresh data.
                        self.pick(Pick::Output, -1);
                    }
                    Some(Hit::Device(i)) => {
                        self.picking = false;
                        self.pick(Pick::Output, i as isize);
                    }
                    Some(Hit::Mic) => self.pick(Pick::MicMute, 0),
                    Some(Hit::Play) => self.pick(Pick::PlayPause, 0),
                    Some(Hit::Next) => self.pick(Pick::Next, 0),
                    Some(Hit::Prev) => self.pick(Pick::Previous, 0),
                    Some(Hit::Tile(i)) => {
                        self.hide(win);
                        self.pick(Pick::Tile, i as isize);
                    }
                    Some(Hit::Battery(_)) => {
                        self.hide(win);
                        self.pick(Pick::Devices, 0);
                    }
                    Some(Hit::Toggle(NIGHT)) => {
                        self.state.night = !self.state.night;
                        self.pick(Pick::NightLight, isize::from(self.state.night));
                        self.request_frame(win);
                    }
                    Some(Hit::Toggle(i)) => {
                        // Shown switched at once; the worker's read confirms or undoes it.
                        if let Some(on) = self.radios[i]
                            && !self.radio_busy
                        {
                            self.radios[i] = Some(!on);
                            self.radio_work(win, Some((i, !on)));
                            self.request_frame(win);
                        }
                    }
                    Some(Hit::Power(i)) => {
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
                    Some(Hit::Slider(_) | Hit::Bright(_)) => {}
                    None => {
                        if !Rect::new(MARGIN, MARGIN, pw, ph).contains(x, y) {
                            self.hide(win);
                        }
                    }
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
    p.devices = crow_peripherals::batteries::read();
    // Made-up devices.
    if std::env::var_os("CROWSHELL_SNAPSHOT_BATTERIES").is_some() {
        p.devices = crow_peripherals::batteries::parse(
            "0\t82\t0\t0\tPRO X2 SUPERSTRIKE\n1\t64\t0\t1\tMCHOSE Mix 87-III\n\
             2\t12\t0\t0\tHeadphones\n3\t5\t1\t0\tXbox controller\n",
        );
    }
    p.hover = Some(Hit::Tile(4));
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
    fn radio_states_round_trip() {
        for a in [None, Some(false), Some(true)] {
            for b in [None, Some(false), Some(true)] {
                assert_eq!(unpack(pack([a, b])), [a, b]);
            }
        }
    }
}
