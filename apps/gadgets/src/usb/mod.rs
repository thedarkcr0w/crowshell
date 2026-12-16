//! Gadgets on USB screens that are no display of Windows' (Thermalright's Trofeo Vision bar
//! and the other screens of `crow_win32::usbscreen`):
//! `crowshell-gadgets --usb-screen`, a process of its own with no window that is ever shown,
//! which the dock starts when a screen is on in Settings (`usbscreen.ini`).
//!
//! Each gadget chosen for a screen is made as on the desktop and lives in a hidden window of
//! its own ([`Slot`]), which gets its timers, the PC's readings ([`crate::live`]) and what its
//! workers send, as a gadget's frame does. When one of them changes, only its box is drawn
//! again and put over the background in the picture that is kept ([`compose`]), at most as
//! often as the user allows; then that picture is made a JPEG and handed to the screen's thread
//! ([`device`]; RGB565 pixels for the screens that take those), which sends it and sends the
//! last one again within a second. It is drawn at the size the screen's answer named
//! (standing screens upright, square and round ones in the square); until it answered,
//! nothing is drawn. A picture that
//! did not change is not made again. A film or GIF behind them ([`backdrop`]) is read by a
//! thread of its own, at the screen's size, and each of its pictures is put together with the
//! gadgets as they are.
//!
//! While the displays sleep or the PC is locked, a screen that is to keep showing (as it is
//! unless the user said otherwise) gets a new picture at most once a second and its film
//! stops; one that is not shows its own logo, and nothing is drawn for it. Without a screen
//! that is on, the process ends.
//!
//! `--usb-screen --boot` is the copy Windows' task runs as the system when the PC starts,
//! before anyone signs in, from the settings kept in `%ProgramData%`; it lets go of the
//! screens and ends when a user's own one asks ([`LET_GO`]).

pub mod backdrop;
pub mod compose;
pub mod device;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_config::usbscreen::{self, Backdrop, CHOICES, Screen, State, UsbScreens};
use crow_render::Pixels;
use crow_win32::msg::*;
use crow_win32::power::{DisplayWatch, display_on};
use crow_win32::process::Only;
use crow_win32::session::{self, LockWatch};
use crow_win32::signal::{DeviceWatch, Signal, wait_any};
use crow_win32::usbscreen::{Format, Panel, Picture as Sent, dim, rgb565, turn};
use crow_win32::{Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

use crate::designs;
use crate::gadget::{Cx, Gadget, Kit, TOLD, TOLD_END};
use crate::host::Shared;
use crate::store::{Opts, Store};
use backdrop::Back;
use compose::{Kept, Part};
use device::{Ask, Said};

const CLASS: &str = "CrowShell.UsbScreen";
const SLOT_CLASS: &str = "CrowShell.UsbScreenSlot";
const ONLY: &str = "Local\\CrowShell.UsbScreen";
/// The process that only shows the test picture on a screen that is not on.
const ONLY_TEST: &str = "Local\\CrowShell.UsbScreenTest";
/// The one the system runs before anyone signs in.
const ONLY_BOOT: &str = "Local\\CrowShell.UsbScreenBoot";
/// Raised by a user's own program that draws: the one the system runs lets go of the screens
/// and ends. Made by that one, so that every user may raise it.
pub const LET_GO: &str = "Global\\CrowShell.UsbScreen.LetGo";

/// Draw strip `wparam` again: `lparam` 0 all of it, else that gadget's (from 1).
const COMPOSE: u32 = WM_APP + 30;
/// A screen's thread said something.
const SAID: u32 = WM_APP + 31;
/// A named event was raised: `wparam` 0 the settings changed, 1 the test picture, 2 USB
/// devices came or went, 3 a user's own program wants the screens.
const WOKE: u32 = WM_APP + 32;
const START: u32 = WM_APP + 33;
/// A slot's gadget starts.
const SLOT_START: u32 = WM_APP + 34;
/// Strip `wparam`'s film or GIF has a new picture.
const BACK: u32 = WM_APP + 35;

/// The test picture's end.
const T_TEST: usize = 1;
/// Strip `n`'s next picture, when one came too soon after the last: `T_STRIP + n`.
const T_STRIP: usize = 100;
/// How long the test picture is shown.
const TEST_FOR: Duration = Duration::from_secs(10);
/// The size a picture may have (InfoPanel's); quality is lowered until it fits.
pub const CAP: usize = 230_000;
/// Gadgets that change together (the readings come to all at once) are drawn together.
const TOGETHER: Duration = Duration::from_millis(15);
/// While the displays sleep: a picture a second at most.
const SLOWLY: Duration = Duration::from_secs(1);
/// No gadget at all: [`COMPOSE`]'s `lparam` for a new background picture.
const NONE: usize = usize::MAX;

/// What this process is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Mode {
    /// The user's: draws on the screens that are on.
    Mine,
    /// Only the test picture, on this screen, then the end.
    Test(String),
    /// The system's, before anyone signs in.
    Boot,
}

/// A gadget and its settings.
struct Piece {
    gadget: Box<dyn Gadget>,
    opts: Opts,
}

type Pieces = Vec<Rc<RefCell<Piece>>>;

fn hidden(title: &str) -> WindowOptions {
    WindowOptions {
        title: title.into(),
        kind: WindowKind::Dock, // never shown
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    }
}

/// The pieces of a screen's settings, as on the desktop.
fn pieces(kit: &Kit, keys: &[String], sample: bool) -> Pieces {
    keys.iter()
        .filter_map(|k| designs::by_key(k))
        .map(|i| {
            let d = &designs::all()[i];
            let opts = d.opts();
            let gadget = if sample {
                d.kind.sample(kit, &opts)
            } else {
                d.kind.make(kit, &opts)
            };
            Rc::new(RefCell::new(Piece { gadget, opts }))
        })
        .collect()
}

/// The natural sizes of the pieces.
fn sizes(pieces: &Pieces) -> Vec<(f32, f32)> {
    pieces
        .iter()
        .map(|p| p.try_borrow().map_or((1.0, 1.0), |p| p.gadget.size()))
        .collect()
}

/// The size a strip is drawn at, upright, and how far it is turned to be sent.
fn canvas(cfg: &Screen, p: &Panel, auto: u32) -> (u32, u32, u32) {
    let degrees = cfg.turn.unwrap_or(auto);
    let (w, h) = p.wire(cfg.short);
    match degrees {
        90 | 270 => (h, w, degrees),
        _ => (w, h, degrees),
    }
}

/// Opaque BGRA pixels, already turned, as the screen takes them: a JPEG under [`CAP`] where
/// the quality allows (never one it would drop), or its RGB565 pixels.
fn encode(kit: &Kit, cfg: &Screen, panel: &Panel, data: &[u8], size: (u32, u32)) -> Option<Sent> {
    let bytes = match panel.format {
        Format::Rgb565 { big } => rgb565(data, big),
        Format::Jpeg => {
            let (j, _) = kit
                .r
                .jpeg_opaque_within(data, size, cfg.quality, CAP.min(panel.most))
                .inspect_err(|e| eprintln!("USB screen picture not made: {e}"))
                .ok()?;
            (j.len() <= panel.most).then_some(j)?
        }
    };
    Some(Sent {
        width: size.0,
        height: size.1,
        format: panel.format,
        bytes,
    })
}

/// A picture of the whole screen (the test picture) as the screen takes it: darkened, turned
/// and encoded.
fn frame(kit: &Kit, cfg: &Screen, panel: &Panel, p: &Pixels, degrees: u32) -> Option<Sent> {
    let mut data = p.data.clone();
    dim(&mut data, cfg.brightness);
    let (mut data, width, height) = turn(&data, p.width, p.height, degrees);
    data.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|p| p[3] = 255);
    encode(kit, cfg, panel, &data, (width, height))
}

/// A gadget's hidden window: what its frame is on the desktop, without the drawing.
struct Slot {
    id: u32,
    strip: usize,
    /// Which of the strip's gadgets it is.
    index: usize,
    piece: Rc<RefCell<Piece>>,
    shared: Rc<Shared>,
    host: Win,
}

impl Slot {
    fn with(&mut self, win: Win, f: impl FnOnce(&mut dyn Gadget, &mut Cx<'_>)) {
        let shared = self.shared.clone();
        let Ok(mut piece) = self.piece.try_borrow_mut() else {
            return;
        };
        let Piece { gadget, opts } = &mut *piece;
        let mut cx = Cx {
            win,
            kit: &shared.kit,
            opts,
            shared: &shared,
            id: self.id,
            body: PxRect::default(),
            scale: 1.0,
            redraw: false,
            redraw_part: false,
            save: false, // what a gadget changes of itself is not kept
        };
        f(&mut **gadget, &mut cx);
        if cx.redraw || cx.redraw_part {
            self.host
                .post(COMPOSE, self.strip, (self.index + 1) as isize);
        }
    }
}

impl WindowHandler for Slot {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        use crate::frame::{FRESH, WAKE};
        match m.id {
            WM_CREATE => win.post(SLOT_START, 0, 0),
            SLOT_START => {
                self.with(win, |g, cx| g.start(cx));
                self.host
                    .post(COMPOSE, self.strip, (self.index + 1) as isize);
            }
            WAKE | WM_TIMECHANGE => self.with(win, |g, cx| g.wake(cx)),
            FRESH => self.with(win, |g, cx| {
                let now = cx.shared.live.now();
                g.fresh(cx, &now);
            }),
            WM_TIMER => self.with(win, |g, cx| g.timer(cx, m.wparam)),
            WM_POWERBROADCAST => {
                if m.wparam == PBT_APMRESUMEAUTOMATIC as usize {
                    self.with(win, |g, cx| g.wake(cx));
                }
                return None;
            }
            WM_CLOSE => {}
            WM_DESTROY => {
                self.shared.paused.borrow_mut().remove(&self.id);
                self.shared.live.forget(self.id);
            }
            id if (TOLD..TOLD_END).contains(&id) => self.with(win, |g, cx| g.told(cx, id)),
            _ => return None,
        }
        Some(0)
    }
}

/// What a kept picture was made for: size, turn, color, brightness.
type MadeFor = (u32, u32, u32, u32, u32);

/// One screen that is drawn on.
struct Strip {
    key: usize,
    cfg: Screen,
    pieces: Pieces,
    slots: Vec<Window>,
    tx: Sender<Ask>,
    /// The turn the screen's answer asks for.
    auto: u32,
    /// What the screen's answer said it is; nothing is drawn before it came.
    panel: Option<Panel>,
    /// The picture that was sent, and what it was made for: size, turn, color, brightness.
    picture: Option<(Kept, MadeFor)>,
    /// Each gadget as it is in the picture.
    parts: Vec<Part>,
    /// Gadgets that changed since.
    dirty: Vec<bool>,
    /// All of it is to be drawn again.
    all: bool,
    back: Back,
    /// What the background was made of: its settings and the screen's size.
    back_for: Option<(Backdrop, (u32, u32))>,
    /// When the last picture was drawn, and whether another one waits for its turn.
    last: Option<Instant>,
    due: bool,
    test_until: Option<Instant>,
    /// It shows its own logo now: nothing is drawn.
    paused: bool,
    /// The displays sleep and it keeps showing: slowly, its film stopped.
    slow: bool,
}

impl Drop for Strip {
    fn drop(&mut self) {
        let _ = self.tx.send(Ask::Quit);
    }
}

struct Host {
    shared: Rc<Shared>,
    slot_class: WindowClass,
    strips: Vec<Strip>,
    next_key: usize,
    next_id: u32,
    mode: Mode,
    said_tx: Sender<(String, Said)>,
    said_rx: Receiver<(String, Said)>,
    state: State,
    /// What Windows says: the displays are on, the PC is locked.
    display: bool,
    locked: bool,
    trace: bool,
    _display: Option<DisplayWatch>,
    _lock: Option<LockWatch>,
    _devices: Option<DeviceWatch>,
}

impl Host {
    fn settings(&self) -> UsbScreens {
        match self.mode {
            Mode::Boot => UsbScreens::machine_path()
                .map(|p| UsbScreens::load_from(&p))
                .unwrap_or_default(),
            _ => UsbScreens::load(),
        }
    }

    fn add(&mut self, win: Win, cfg: Screen) {
        let key = self.next_key;
        self.next_key += 1;
        let (tx, rx) = channel();
        let said = self.said_tx.clone();
        let serial = cfg.serial.clone();
        let resend = Duration::from_millis(u64::from(cfg.resend));
        let spawned = std::thread::Builder::new()
            .name("usb-screen".into())
            .spawn(move || {
                let say = |s| {
                    if said.send((serial.clone(), s)).is_ok() {
                        win.post(SAID, 0, 0);
                    }
                };
                if awake() {
                    device::run(Dropping, rx, resend, say);
                } else {
                    device::run(device::Real(serial.clone()), rx, resend, say);
                }
            });
        if let Err(e) = spawned {
            eprintln!("USB screen not started: {e}");
            return;
        }
        let auto = self.state.get(&cfg.serial).map_or(0, |s| s.turn);
        let mut strip = Strip {
            key,
            cfg,
            pieces: Vec::new(),
            slots: Vec::new(),
            tx,
            auto,
            panel: None,
            picture: None,
            parts: Vec::new(),
            dirty: Vec::new(),
            all: true,
            back: Back::Color,
            back_for: None,
            last: None,
            due: false,
            test_until: None,
            paused: false,
            slow: false,
        };
        if matches!(self.mode, Mode::Test(_)) {
            strip.test_until = Some(Instant::now() + TEST_FOR);
            win.set_timer(T_TEST, TEST_FOR.as_millis() as u32);
        } else {
            self.fill(win, &mut strip);
        }
        self.strips.push(strip);
        // As things are now: the background at once, the gadgets as their readings come.
        self.rest(win);
        win.post(COMPOSE, key, 0);
    }

    /// Makes the strip's gadgets and their windows.
    fn fill(&mut self, win: Win, strip: &mut Strip) {
        strip.slots.clear();
        strip.pieces = pieces(&self.shared.kit, &strip.cfg.gadgets, false);
        strip.parts.clear();
        strip.dirty = vec![false; strip.pieces.len()];
        strip.all = true;
        for (index, piece) in strip.pieces.iter().enumerate() {
            self.next_id += 1;
            let slot = Slot {
                id: self.next_id,
                strip: strip.key,
                index,
                piece: piece.clone(),
                shared: self.shared.clone(),
                host: win,
            };
            match Window::create(
                &self.slot_class,
                &hidden("USB screen gadget"),
                Box::new(slot),
            ) {
                Ok(w) => strip.slots.push(w),
                Err(e) => eprintln!("USB screen gadget not made: {e}"),
            }
        }
    }

    /// Reads the settings again.
    fn reload(&mut self, win: Win) {
        if matches!(self.mode, Mode::Test(_)) {
            return;
        }
        let all = self.settings();
        let mut strips = std::mem::take(&mut self.strips);
        strips.retain(|s| all.get(&s.cfg.serial).on);
        let mut told = false;
        for s in &mut strips {
            let cfg = all.get(&s.cfg.serial);
            let refill = cfg.gadgets != s.cfg.gadgets;
            if cfg.resend != s.cfg.resend {
                let _ =
                    s.tx.send(Ask::Resend(Duration::from_millis(u64::from(cfg.resend))));
            }
            s.cfg = cfg;
            s.all = true;
            if refill {
                self.fill(win, s);
                // What Settings says it shows: the gadgets there are now, not those it began with.
                let seen = self.state.get_mut(&s.cfg.serial);
                if !seen.trouble && seen.status.starts_with("Showing ") {
                    let now = showing(s.pieces.len());
                    told |= seen.status != now;
                    seen.status = now;
                }
            }
            win.post(COMPOSE, s.key, 0);
        }
        self.strips = strips;
        if told
            && self.mode != Mode::Boot
            && let Err(e) = self.state.save()
        {
            eprintln!("USB screens' state not kept: {e}");
        }
        for cfg in all.screens.iter().filter(|c| c.on) {
            if !self.strips.iter().any(|s| s.cfg.serial == cfg.serial) {
                self.add(win, cfg.clone());
            }
        }
        if self.strips.is_empty() {
            post_quit(0);
        }
        self.rest(win);
    }

    /// Something of strip `key` changed: gadget `slot` (from 1; 0 all, [`NONE`] none) or,
    /// with `film`, its background. Drawn now, or as soon as it may be.
    fn ask(&mut self, win: Win, key: usize, slot: usize, film: bool) {
        let Some(s) = self.strips.iter_mut().find(|s| s.key == key) else {
            return;
        };
        match slot {
            0 => s.all = true,
            NONE => {}
            i => {
                if let Some(d) = s.dirty.get_mut(i - 1) {
                    *d = true;
                }
            }
        }
        if s.due || s.paused {
            return;
        }
        let now = Instant::now();
        let testing = s.test_until.is_some_and(|t| t > now);
        let gap = if s.slow {
            SLOWLY
        } else {
            let fps = match s.back.moves() {
                true => s.cfg.rate.max(s.cfg.backdrop.fps),
                false => s.cfg.rate,
            };
            Duration::from_millis(1000 / u64::from(fps.clamp(1, 60)))
        };
        let wait = match s.last {
            Some(last) if !testing => (last + gap).saturating_duration_since(now),
            _ => Duration::ZERO,
        };
        let wait = if film { wait } else { wait.max(TOGETHER) };
        if wait.is_zero() {
            self.draw(win, key);
        } else {
            s.due = true;
            win.set_timer(T_STRIP + key, wait.as_millis() as u32 + 1);
        }
    }

    /// Draws what changed of strip `key` and hands the picture to its thread.
    fn draw(&mut self, win: Win, key: usize) {
        let Host {
            shared,
            strips,
            trace,
            ..
        } = self;
        let Some(s) = strips.iter_mut().find(|s| s.key == key) else {
            return;
        };
        let (false, Some(panel)) = (s.paused, s.panel) else {
            return;
        };
        let begun = Instant::now();
        s.last = Some(begun);
        let kit = &shared.kit;
        let (w, h, degrees) = canvas(&s.cfg, &panel, s.auto);
        if s.test_until.is_some_and(|t| t > begun) {
            let p = compose::test_picture(kit, w, h);
            if let Some(pic) = frame(kit, &s.cfg, &panel, &p, degrees) {
                let _ = s.tx.send(Ask::Frame(Arc::new(pic)));
            }
            s.all = true;
            return;
        }
        let wanted = (s.cfg.backdrop.clone(), (w, h));
        if s.back_for.as_ref() != Some(&wanted) {
            // The old one's thread ends before the new one begins.
            s.back = Back::Color;
            let (back, why) = Back::load(&kit.r, &s.cfg.backdrop, (w, h), Some((win, BACK, key)));
            if let Some(why) = why {
                eprintln!("USB screen: {why}");
            }
            back.pause(s.slow || s.paused);
            s.back = back;
            s.back_for = Some(wanted);
            s.all = true;
        }
        let b = &s.cfg;
        let made_for = (w, h, degrees, b.backdrop.color, b.brightness);
        if s.picture.as_ref().is_none_or(|p| p.1 != made_for) {
            let p = Kept::new((w, h), degrees, b.backdrop.color, b.brightness);
            s.picture = Some((p, made_for));
            s.all = true;
        }
        let at = s.cfg.where_they_go(&sizes(&s.pieces), (w as f32, h as f32));
        let whole = (0, 0, w as i32, h as i32);
        let mut areas = Vec::new();
        if s.all || s.parts.len() != s.pieces.len() {
            s.parts.resize_with(s.pieces.len(), Part::default);
            s.all = true;
            areas.push(whole);
        }
        let once = s.all;
        for (i, part) in s.parts.iter_mut().enumerate() {
            let (Some(p), Some(at)) = (s.pieces.get(i), at.get(i)) else {
                continue;
            };
            if !(s.all || s.dirty.get(i).copied().unwrap_or(true)) {
                continue;
            }
            let Ok(p) = p.try_borrow() else { continue };
            if let Some(a) = compose::redraw(kit, &*p.gadget, *at, part) {
                areas.push(a);
            }
        }
        s.all = false;
        s.dirty.iter_mut().for_each(|d| *d = false);
        if s.back.fresh() {
            areas = vec![whole];
        }
        let drawn = begun.elapsed();
        if areas.is_empty() {
            return; // nothing changed: the thread sends the last picture again
        }
        let Some((picture, _)) = &mut s.picture else {
            return;
        };
        let parts = &s.parts;
        s.back.with(|f| {
            for a in &areas {
                picture.redo(*a, f, parts);
            }
        });
        let put = begun.elapsed();
        if let Some(pic) = encode(kit, &s.cfg, &panel, &picture.out, picture.sent()) {
            if *trace {
                eprintln!(
                    "USB screen {key}: gadgets {:.1} ms, put together {:.1} ms, encoded {:.1} ms, \
                     {} bytes, {} areas",
                    drawn.as_secs_f64() * 1000.0,
                    (put - drawn).as_secs_f64() * 1000.0,
                    (begun.elapsed() - put).as_secs_f64() * 1000.0,
                    pic.bytes.len(),
                    areas.len()
                );
            }
            let _ = s.tx.send(Ask::Frame(Arc::new(pic)));
        }
        if once {
            // What was used to draw all of it (and to read a background) is let go of.
            crow_win32::memory::give_back();
        }
    }

    /// The displays went off or on, the PC was locked or unlocked.
    fn rest(&mut self, win: Win) {
        let asleep = (!self.display || self.locked) && !awake();
        // The test picture is asked for by hand, and nobody sees the system's: shown whatever
        // the displays do.
        let always = self.mode != Mode::Mine;
        let kept = always || self.strips.iter().any(|s| s.cfg.keep);
        // Gadgets and their readings go on while some screen keeps showing.
        let lively = !asleep || kept;
        let was = self.shared.display_on.get() && !self.shared.live.locked.get();
        self.shared.display_on.set(lively);
        self.shared.live.locked.set(!lively);
        for s in &mut self.strips {
            let pause = asleep && !(always || s.cfg.keep);
            let slow = asleep && !pause;
            if s.paused != pause {
                s.paused = pause;
                let _ = s.tx.send(Ask::Pause(pause));
                if pause {
                    // Let go of what is kept to draw it; all of it is drawn again later.
                    s.picture = None;
                    s.parts = Vec::new();
                    crow_win32::memory::give_back();
                } else {
                    s.all = true;
                    win.post(COMPOSE, s.key, 0);
                }
            }
            if s.slow != slow {
                s.slow = slow;
            }
            s.back.pause(pause || slow);
        }
        if lively && !was {
            for s in &self.strips {
                for w in &s.slots {
                    w.win().post(crate::frame::WAKE, 0, 0);
                }
            }
        }
    }

    /// What the screens' threads said: kept for Settings.
    fn heard(&mut self, win: Win) {
        let mut changed = false;
        while let Ok((serial, said)) = self.said_rx.try_recv() {
            let n = self.strips.iter().find(|s| s.cfg.serial == serial);
            let count = n.map_or(0, |s| s.pieces.len());
            let seen = self.state.get_mut(&serial);
            let before = seen.clone();
            match said {
                Said::Hello(h) => {
                    let panel = h.panel();
                    seen.name = h.name();
                    seen.turn = h.turn();
                    let p = panel.unwrap_or(Panel {
                        width: 0,
                        height: 0,
                        short: 0,
                        base: 0,
                        ..Panel::BAR
                    });
                    (seen.width, seen.height, seen.short, seen.base) =
                        (p.width, p.height, p.short, p.base);
                    seen.untested = panel.is_none_or(|p| p.untested);
                    if let Some(s) = self.strips.iter_mut().find(|s| s.cfg.serial == serial) {
                        s.auto = h.turn();
                        s.panel = panel;
                        s.all = true;
                        win.post(COMPOSE, s.key, 0);
                    }
                }
                Said::Showing => {
                    seen.status = match self.mode {
                        Mode::Test(_) => "Showing the test picture".into(),
                        _ => showing(count),
                    };
                    seen.trouble = false;
                }
                Said::State(text, bad) => {
                    (seen.status, seen.trouble) = (text, bad);
                    // It may be the system's, from before the sign-in, that holds it.
                    if bad && self.mode == Mode::Mine {
                        Signal::raise_named(LET_GO);
                    }
                }
            }
            changed |= *seen != before;
        }
        // Nobody reads what the system's finds out.
        if changed
            && self.mode != Mode::Boot
            && let Err(e) = self.state.save()
        {
            eprintln!("USB screens' state not kept: {e}");
        }
    }

    fn test(&mut self, win: Win) {
        let until = Instant::now() + TEST_FOR;
        for s in &mut self.strips {
            s.test_until = Some(until);
            win.post(COMPOSE, s.key, 0);
        }
        win.set_timer(T_TEST, TEST_FOR.as_millis() as u32);
    }
}

impl WindowHandler for Host {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            WM_CREATE => {
                self.shared.host.set(Some(win));
                self._display = DisplayWatch::start(win)
                    .inspect_err(|e| eprintln!("display state unknown: {e}"))
                    .ok();
                self._lock = LockWatch::start(win)
                    .inspect_err(|e| eprintln!("locking unknown: {e}"))
                    .ok();
                win.post(START, 0, 0);
            }
            START => {
                self._devices = watch(win, self.mode == Mode::Boot);
                match self.mode.clone() {
                    Mode::Test(serial) => {
                        let cfg = UsbScreens::load().get(&serial);
                        self.add(win, cfg);
                    }
                    Mode::Mine => {
                        // The system's, from before the sign-in, lets go of the screens.
                        Signal::raise_named(LET_GO);
                        self.reload(win);
                    }
                    Mode::Boot => self.reload(win),
                }
            }
            COMPOSE => self.ask(win, m.wparam, m.lparam as usize, false),
            BACK => self.ask(win, m.wparam, NONE, true),
            SAID => self.heard(win),
            WOKE => match m.wparam {
                0 => self.reload(win),
                1 => self.test(win),
                3 => post_quit(0),
                _ => {
                    for s in &self.strips {
                        let _ = s.tx.send(Ask::Devices);
                    }
                }
            },
            WM_TIMER if m.wparam == T_TEST => {
                win.kill_timer(T_TEST);
                if matches!(self.mode, Mode::Test(_)) {
                    post_quit(0);
                } else {
                    for s in &mut self.strips {
                        s.test_until = None;
                        s.all = true;
                        win.post(COMPOSE, s.key, 0);
                    }
                }
            }
            WM_TIMER if m.wparam >= T_STRIP => {
                win.kill_timer(m.wparam);
                let key = m.wparam - T_STRIP;
                if let Some(s) = self.strips.iter_mut().find(|s| s.key == key) {
                    s.due = false;
                }
                self.draw(win, key);
            }
            WM_TIMER if m.wparam == crate::live::TIMER => {
                self.shared.live.tick(&self.shared, win);
            }
            crate::host::LIVE => self.shared.live.answered(win),
            crate::host::LIVE_LOOK => self.shared.live.tick(&self.shared, win),
            crate::host::PAUSED => {}
            _ if let Some(locked) = session::locked(&m) => {
                self.locked = locked;
                self.rest(win);
            }
            WM_POWERBROADCAST => {
                if let Some(on) = display_on(&m) {
                    self.display = on;
                    self.rest(win);
                } else if m.wparam == PBT_APMRESUMEAUTOMATIC as usize {
                    for s in &self.strips {
                        let _ = s.tx.send(Ask::Devices);
                    }
                }
                return None;
            }
            WM_DESTROY => {
                self.shared.host.set(None);
                self.strips.clear();
                post_quit(0);
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Measuring (`CROWSHELL_MEASURE_AWAKE=1` with `CROWSHELL_TEST_MONITOR`): drawn as when
/// the displays are on, whatever they are.
fn awake() -> bool {
    std::env::var_os("CROWSHELL_TEST_MONITOR").is_some()
        && std::env::var_os("CROWSHELL_MEASURE_AWAKE").is_some()
}

/// Measuring: a screen that is not there, which answers as the 9.16" bar does and lets every
/// picture fall: all is drawn and made as for the real one, nothing touches a device.
struct Dropping;

struct Dropped {
    greeted: bool,
}

impl crow_win32::usbscreen::Link for Dropped {
    fn put(&mut self, _: crow_win32::usbscreen::Checked<'_>) -> crow_win32::Result<()> {
        Ok(())
    }

    fn get(&mut self, into: &mut [u8], _ms: u32) -> crow_win32::Result<usize> {
        let n = into.len().min(crow_win32::usbscreen::PACKET);
        into[..n].fill(0);
        // The handshake's answer (the bar, built in upright), then acknowledgements.
        (into[0], into[1], into[8]) = (3, 0xFF, 1);
        if !self.greeted {
            (into[20], into[22]) = (1, 2);
            self.greeted = true;
        }
        Ok(n)
    }
}

impl device::Port for Dropping {
    type Link = Dropped;

    fn here(&self) -> bool {
        true
    }

    fn wire(&self) -> crow_win32::usbscreen::Wire {
        crow_win32::usbscreen::Wire::Ly
    }

    fn open(&mut self) -> crow_win32::Result<Dropped> {
        Ok(Dropped { greeted: false })
    }
}

/// Raises the host's [`WOKE`] when the settings change, the test picture is asked for, USB
/// devices come and go, or (`boot`) a user's own program wants the screens: a thread that
/// waits for those events.
fn watch(win: Win, boot: bool) -> Option<DeviceWatch> {
    let devices_name = format!("CrowShell.UsbScreen.Devices.{}", std::process::id());
    let signals = (|| {
        Some((
            Signal::named(usbscreen::CHANGED).ok()?,
            Signal::named(usbscreen::TEST).ok()?,
            Signal::named(&devices_name).ok()?,
            Signal::named(&devices_name).ok()?,
        ))
    })();
    let Some((changed, test, devices, raised)) = signals else {
        eprintln!("USB screens: events unavailable");
        return None;
    };
    let let_go = if boot {
        Signal::named_for_users(LET_GO)
            .inspect_err(|e| eprintln!("USB screens: no one can take them over: {e}"))
            .ok()
    } else {
        None
    };
    let wait = move || {
        let mut all = vec![&changed, &test, &devices];
        all.extend(let_go.as_ref());
        while let Some(i) = wait_any(&all, None) {
            win.post(WOKE, i, 0);
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name("usb-events".into())
        .spawn(wait)
    {
        eprintln!("USB screens: {e}");
    }
    Some(DeviceWatch::usb(raised))
}

/// Draws on the USB screens that are on, until none is.
pub fn run(mode: Mode) -> crow_win32::Result<()> {
    let only = match mode {
        Mode::Mine => ONLY,
        Mode::Test(_) => ONLY_TEST,
        Mode::Boot => ONLY_BOOT,
    };
    // A check or a measurement is never taken for the user's own.
    let only = match std::env::var_os("CROWSHELL_TEST_MONITOR") {
        Some(_) => format!("{only}.{}", std::process::id()),
        None => only.to_string(),
    };
    let Some(_only) = Only::one(&only, 3000) else {
        // One runs: it is told.
        match mode {
            Mode::Test(_) => Signal::raise_named(usbscreen::TEST),
            Mode::Mine => Signal::raise_named(usbscreen::CHANGED),
            Mode::Boot => false,
        };
        return Ok(());
    };
    let settings = match mode {
        Mode::Boot => UsbScreens::machine_path().map(|p| UsbScreens::load_from(&p)),
        _ => Some(UsbScreens::load()),
    };
    if !matches!(mode, Mode::Test(_)) && !settings.is_some_and(|s| s.any_on()) {
        return Ok(());
    }
    crow_ui::glass::load();
    let mut shared = Shared::new(Store::default())?;
    // Never on a display: nothing covers them.
    shared.hidden = true;
    let (said_tx, said_rx) = channel();
    let host = Host {
        trace: shared.trace,
        shared: Rc::new(shared),
        slot_class: WindowClass::register(SLOT_CLASS)?,
        strips: Vec::new(),
        next_key: 0,
        next_id: 0,
        mode,
        said_tx,
        said_rx,
        state: State::load(),
        display: true,
        locked: false,
        _display: None,
        _lock: None,
        _devices: None,
    };
    let class = WindowClass::register(CLASS)?;
    let window = Window::create(&class, &hidden("USB screens"), Box::new(host))?;
    run_message_loop();
    drop(window);
    Ok(())
}

/// A screen's settings for a snapshot: from `ini` when one is given, else the user's (with
/// `CROWSHELL_SNAPSHOT_USBSCREEN=demo`, the usual ones); `serial`'s, else the first one's.
fn snapshot_settings(ini: Option<&str>, serial: Option<&str>) -> Screen {
    let demo = std::env::var("CROWSHELL_SNAPSHOT_USBSCREEN").is_ok_and(|v| v == "demo");
    let all = match ini {
        Some(p) => UsbScreens::load_from(std::path::Path::new(p)),
        None if demo => UsbScreens::default(),
        None => UsbScreens::load(),
    };
    match serial {
        Some(s) => all.get(s),
        None => all
            .screens
            .first()
            .cloned()
            .unwrap_or_else(|| Screen::new("demo")),
    }
}

/// Draws what a screen shows to a PNG, with made-up numbers, upright and darkened as set:
/// for review. `test`: the test picture.
pub fn snapshot(out: &str, serial: Option<&str>, test: bool) -> crow_win32::Result<()> {
    let cfg = snapshot_settings(None, serial);
    let kit = Kit::new()?;
    let (w, h, _) = usbscreen::canvas(&cfg, State::load().get(&cfg.serial));
    let p = if test {
        let mut p = compose::test_picture(&kit, w, h);
        dim(&mut p.data, cfg.brightness);
        p
    } else {
        let pieces = pieces(&kit, &cfg.gadgets, true);
        let at = cfg.where_they_go(&sizes(&pieces), (w as f32, h as f32));
        let parts: Vec<Part> = pieces
            .iter()
            .zip(&at)
            .map(|(p, at)| compose::part(&kit, &*p.borrow().gadget, *at))
            .collect();
        let (back, why) = backdrop::still_of(&kit.r, &cfg.backdrop, (w, h));
        if let Some(why) = why {
            eprintln!("{why}");
        }
        let frame = backdrop::Frame {
            data: back.data,
            size: (w, h),
            at: (0, 0),
        };
        let mut picture = Kept::new((w, h), 0, cfg.backdrop.color, cfg.brightness);
        picture.redo((0, 0, w as i32, h as i32), Some(&frame), &parts);
        Pixels {
            width: w,
            height: h,
            data: picture.out,
        }
    };
    kit.r.save(&p, out)?;
    println!("USB screen snapshot {out}");
    Ok(())
}

/// The palette's cells, in pixels.
const CELL: (u32, u32) = (240, 135);
const CELLS_ACROSS: u32 = 4;

/// What Settings' editor draws with, into the folder `dir`: the background as the screen of
/// `serial` (settings in `ini`) shows it (`back.jpg`, darkened, not dimmed by the
/// brightness), each of its gadgets with made-up numbers (`gadgets.png`, one under the other)
/// and, with `palette`, every gadget there is to choose (`palette.png`); `parts.txt` says
/// where each is and how large it is.
pub fn parts(dir: &str, ini: &str, serial: &str, palette: bool) -> crow_win32::Result<()> {
    let cfg = snapshot_settings(Some(ini), Some(serial));
    let kit = Kit::new()?;
    let dir = std::path::Path::new(dir);
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let (w, h, degrees) = usbscreen::canvas(&cfg, State::load().get(&cfg.serial));
    let mut text = format!("screen {w} {h} {degrees}\n");
    let (back, why) = backdrop::still_of(&kit.r, &cfg.backdrop, (w, h));
    if let Some(why) = why {
        text.push_str(&format!("note {why}\n"));
    }
    kit.r.save(&back, &at("back.jpg"))?;
    drop(back);
    // Each gadget twice as large as it is, or as large as fits 640 pixels.
    let pieces = pieces(&kit, &cfg.gadgets, true);
    let natural = sizes(&pieces);
    let scale = |(nw, nh): (f32, f32)| (640.0 / nw.max(nh).max(1.0)).min(2.0);
    // With room around each for what it draws beyond its size (`m` pixels).
    let room = |(nw, nh): (f32, f32), k: f32| (nw.max(nh) * k * 0.04).ceil().max(4.0);
    let mut y = 0.0f32;
    let mut sheet = Vec::new();
    let mut sheet_w = 1.0f32;
    for (i, n) in natural.iter().enumerate() {
        let k = scale(*n);
        let m = room(*n, k);
        let (pw, ph) = ((n.0 * k + 2.0 * m).ceil(), (n.1 * k + 2.0 * m).ceil());
        sheet.push((y + m, m, k));
        text.push_str(&format!(
            "g {i} 0 {} {} {} {} {} {k} {m}\n",
            y as u32, pw as u32, ph as u32, n.0, n.1
        ));
        y += ph;
        sheet_w = sheet_w.max(pw);
    }
    let drawn = kit.r.pixels(sheet_w as u32, (y as u32).max(1), 96, |c| {
        for (p, (y, m, k)) in pieces.iter().zip(&sheet) {
            c.moved(*m, *y, |c| {
                c.scaled((0.0, 0.0), (*k, *k), |c| {
                    p.borrow()
                        .gadget
                        .draw(c, &kit, crate::gadget::Look::default())
                });
            });
        }
    })?;
    kit.r.save(&drawn, &at("gadgets.png"))?;
    drop(drawn);
    if palette {
        let rows = (CHOICES.len() as u32).div_ceil(CELLS_ACROSS);
        let keys: Vec<String> = CHOICES.iter().map(|c| c.0.to_string()).collect();
        let all = pieces_of_all(&kit, &keys);
        let drawn = kit
            .r
            .pixels(CELL.0 * CELLS_ACROSS, CELL.1 * rows, 96, |c| {
                for (i, (_, g)) in all.iter().enumerate() {
                    let Some(g) = g else { continue };
                    let (cx, cy) = (
                        (i as u32 % CELLS_ACROSS * CELL.0) as f32,
                        (i as u32 / CELLS_ACROSS * CELL.1) as f32,
                    );
                    let (nw, nh) = g.size();
                    let k = ((CELL.0 as f32 - 20.0) / nw.max(1.0))
                        .min((CELL.1 as f32 - 20.0) / nh.max(1.0));
                    let (x, y) = (
                        cx + (CELL.0 as f32 - nw * k) / 2.0,
                        cy + (CELL.1 as f32 - nh * k) / 2.0,
                    );
                    c.moved(x, y, |c| {
                        c.scaled((0.0, 0.0), (k, k), |c| {
                            g.draw(c, &kit, crate::gadget::Look::default())
                        });
                    });
                }
            })?;
        kit.r.save(&drawn, &at("palette.png"))?;
        for (i, (key, g)) in all.iter().enumerate() {
            let (nw, nh) = g.as_ref().map_or((1.0, 1.0), |g| g.size());
            text.push_str(&format!(
                "p {key} {} {} {} {} {nw} {nh}\n",
                i as u32 % CELLS_ACROSS * CELL.0,
                i as u32 / CELLS_ACROSS * CELL.1,
                CELL.0,
                CELL.1
            ));
        }
    }
    std::fs::write(dir.join("parts.txt"), text).map_err(crow_win32::Error::from)
}

/// Every gadget of `keys` with made-up numbers, by key.
fn pieces_of_all(kit: &Kit, keys: &[String]) -> Vec<(String, Option<Box<dyn Gadget>>)> {
    keys.iter()
        .map(|k| {
            let g = designs::by_key(k).map(|i| {
                let d = &designs::all()[i];
                d.kind.sample(kit, &d.opts())
            });
            (k.clone(), g)
        })
        .collect()
}

/// What Settings says a screen shows.
fn showing(gadgets: usize) -> String {
    match gadgets {
        1 => "Showing 1 gadget".into(),
        n => format!("Showing {n} gadgets"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_is_a_gadget() {
        for (key, _) in usbscreen::CHOICES {
            let found = designs::by_key(key).map(|i| designs::all()[i].key());
            assert_eq!(found.as_deref(), Some(key));
        }
    }

    #[test]
    fn canvases_turn() {
        let mut cfg = Screen::new("x");
        let bar = Panel::BAR;
        assert_eq!(canvas(&cfg, &bar, 0), (1920, 462, 0));
        assert_eq!(canvas(&cfg, &bar, 180), (1920, 462, 180));
        cfg.short = false;
        assert_eq!(canvas(&cfg, &bar, 180), (1920, 480, 180));
        cfg.turn = Some(90);
        assert_eq!(canvas(&cfg, &bar, 180), (480, 1920, 90));
        cfg.turn = Some(0);
        assert_eq!(canvas(&cfg, &bar, 180), (1920, 480, 0));
        // A panel sent standing (the 6.86" at SUB 2: 480 x 1280, turned a quarter) is drawn
        // lying, as it is seen; one turned by hand is drawn upright.
        let standing = Panel {
            width: 1280,
            height: 480,
            short: 480,
            base: 90,
            ..bar
        };
        cfg.turn = None;
        assert_eq!(canvas(&cfg, &standing, 90), (1280, 480, 90));
        cfg.turn = Some(0);
        assert_eq!(canvas(&cfg, &standing, 90), (480, 1280, 0));
        // Settings works it out from what the screen said of itself: the same.
        for panel in [bar, standing] {
            for turn in [None, Some(0), Some(90), Some(180), Some(270)] {
                for short in [true, false] {
                    cfg.turn = turn;
                    cfg.short = short;
                    let seen = usbscreen::Seen {
                        width: panel.width,
                        height: panel.height,
                        short: panel.short,
                        base: panel.base,
                        turn: 90,
                        ..Default::default()
                    };
                    assert_eq!(
                        canvas(&cfg, &panel, 90),
                        usbscreen::canvas(&cfg, Some(&seen))
                    );
                }
            }
        }
    }

    #[test]
    fn strips_become_pictures_the_screen_takes() {
        let _com = crow_win32::com::init_sta();
        let kit = Kit::new().unwrap();
        let mut cfg = Screen::new("x");
        cfg.brightness = 50;
        let pieces = pieces(&kit, &cfg.gadgets, true);
        assert_eq!(pieces.len(), cfg.gadgets.len());
        let bar = Panel::BAR;
        let (w, h, degrees) = canvas(&cfg, &bar, 180);
        assert_eq!((w, h, degrees), (1920, 462, 180));
        let at = cfg.where_they_go(&sizes(&pieces), (w as f32, h as f32));
        let parts: Vec<Part> = pieces
            .iter()
            .zip(&at)
            .map(|(p, at)| compose::part(&kit, &*p.borrow().gadget, *at))
            .collect();
        let mut picture = Kept::new((w, h), degrees, 0, cfg.brightness);
        picture.redo((0, 0, w as i32, h as i32), None, &parts);
        // Half as bright: nothing brighter than half.
        assert!(
            picture
                .out
                .chunks(4)
                .all(|c| c[..3].iter().all(|v| *v <= 128))
        );
        // Something was drawn.
        assert!(
            picture
                .out
                .chunks(4)
                .any(|c| c[..3].iter().any(|v| *v > 40))
        );
        let j = encode(&kit, &cfg, &bar, &picture.out, picture.sent()).unwrap();
        assert!(j.bytes.len() <= CAP && j.bytes.starts_with(&[0xFF, 0xD8]));
        assert!(bar.fits(&j));
        let t = compose::test_picture(&kit, 480, 1920);
        let j = frame(&kit, &cfg, &bar, &t, 90).unwrap();
        assert!(j.bytes.len() <= CAP && bar.fits(&j));
        // A screen of RGB565 pixels, square.
        let small = Panel {
            width: 320,
            height: 320,
            short: 320,
            format: Format::Rgb565 { big: true },
            most: 320 * 320 * 2,
            ..bar
        };
        let (w, h, degrees) = canvas(&cfg, &small, 0);
        let mut kept = Kept::new((w, h), degrees, 0x102030, 100);
        kept.redo((0, 0, w as i32, h as i32), None, &[]);
        let j = encode(&kit, &cfg, &small, &kept.out, kept.sent()).unwrap();
        assert_eq!(
            (j.width, j.height, j.bytes.len()),
            (320, 320, 320 * 320 * 2)
        );
        assert!(small.fits(&j));
    }

    #[test]
    fn a_gadget_that_did_not_change_is_the_same_part() {
        let _com = crow_win32::com::init_sta();
        let kit = Kit::new().unwrap();
        let p = pieces(&kit, &["cpu".to_string()], true);
        let g = &*p[0].borrow().gadget;
        let a = compose::part(&kit, g, (10.5, 20.0, 1.5));
        let b = compose::part(&kit, g, (10.5, 20.0, 1.5));
        assert!(a.same(&b));
        // With room around it for what is drawn beyond its size.
        assert!(a.at.0 < 10 && a.at.1 < 20);
        let c = compose::part(&kit, g, (11.0, 20.0, 1.5));
        assert!(!a.same(&c));
    }
}
