//! Gadgets on USB screens that are no display of Windows' (Thermalright's Trofeo Vision bar):
//! `crowshell-gadgets --usb-screen`, a process of its own with no window that is ever shown,
//! which the dock starts when a screen is on in Settings (`usbscreen.ini`).
//!
//! Each gadget chosen for a screen is made as on the desktop and lives in a hidden window of
//! its own ([`Slot`]), which gets its timers, the PC's readings ([`crate::live`]) and what its
//! workers send, as a gadget's frame does. When one of them changes, the strip is drawn again
//! ([`compose`]: their own drawing, side by side on black), at most as often as the user
//! allows, turned and darkened as they said, made a JPEG, and handed to the screen's thread
//! ([`device`]), which sends it and sends the last one again within a second.
//!
//! Nothing is drawn or sent while the display is off or the PC is locked: the screen shows its
//! own logo then. Without a screen that is on, the process ends.

pub mod compose;
pub mod device;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crow_config::usbscreen::{self, Screen, State, UsbScreens};
use crow_render::Pixels;
use crow_win32::msg::*;
use crow_win32::power::{DisplayWatch, display_on};
use crow_win32::process::Only;
use crow_win32::session::{self, LockWatch};
use crow_win32::signal::{DeviceWatch, Signal, wait_any};
use crow_win32::usbscreen::{MOST_JPEG, Panel, dim, turn};
use crow_win32::{Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

use crate::designs;
use crate::gadget::{Cx, Gadget, Kit, TOLD, TOLD_END};
use crate::host::Shared;
use crate::store::{Opts, Store};
use device::{Ask, Said};

const CLASS: &str = "CrowShell.UsbScreen";
const SLOT_CLASS: &str = "CrowShell.UsbScreenSlot";
const ONLY: &str = "Local\\CrowShell.UsbScreen";
/// The process that only shows the test picture on a screen that is not on.
const ONLY_TEST: &str = "Local\\CrowShell.UsbScreenTest";

/// Draw strip `wparam` again.
const COMPOSE: u32 = WM_APP + 30;
/// A screen's thread said something.
const SAID: u32 = WM_APP + 31;
/// A named event was raised: `wparam` 0 the settings changed, 1 the test picture, 2 USB
/// devices came or went.
const WOKE: u32 = WM_APP + 32;
const START: u32 = WM_APP + 33;
/// A slot's gadget starts.
const SLOT_START: u32 = WM_APP + 34;

/// The test picture's end.
const T_TEST: usize = 1;
/// Strip `n`'s next picture, when one came too soon after the last: `T_STRIP + n`.
const T_STRIP: usize = 100;
/// How long the test picture is shown.
const TEST_FOR: Duration = Duration::from_secs(10);
/// The size a picture may have (InfoPanel's); quality is lowered until it fits.
pub const CAP: usize = 230_000;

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
fn pieces(kit: &Kit, cfg: &Screen, sample: bool) -> Pieces {
    cfg.gadgets
        .iter()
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

/// The size a strip is drawn at, before it is turned.
fn canvas(cfg: &Screen, auto: u32) -> (u32, u32, u32) {
    let p = Panel::BAR;
    let degrees = cfg.turn.unwrap_or(auto);
    let rows = p.rows(cfg.short);
    match degrees {
        90 | 270 => (rows, p.width, degrees),
        _ => (p.width, rows, degrees),
    }
}

/// Draws a strip, upright as the user sees it, darkened as asked.
fn draw(kit: &Kit, cfg: &Screen, pieces: &Pieces, (w, h): (u32, u32), test: bool) -> Pixels {
    let mut p = if test {
        compose::test_picture(kit, w, h)
    } else {
        let held: Vec<_> = pieces.iter().filter_map(|p| p.try_borrow().ok()).collect();
        let all: Vec<&dyn Gadget> = held.iter().map(|p| &*p.gadget).collect();
        compose::strip(kit, &all, cfg.layout, w, h)
    };
    dim(&mut p.data, cfg.brightness);
    p
}

/// A drawn strip as the screen takes it: turned, a JPEG under [`CAP`] where the quality
/// allows, never one the screen would drop.
fn frame(kit: &Kit, cfg: &Screen, p: &Pixels, degrees: u32) -> Option<Vec<u8>> {
    let (data, width, height) = turn(&p.data, p.width, p.height, degrees);
    let turned = Pixels {
        width,
        height,
        data,
    };
    let (j, _) = kit
        .r
        .jpeg_within(&turned, cfg.quality, CAP)
        .inspect_err(|e| eprintln!("USB screen picture not made: {e}"))
        .ok()?;
    (j.len() <= MOST_JPEG).then_some(j)
}

/// A gadget's hidden window: what its frame is on the desktop, without the drawing.
struct Slot {
    id: u32,
    strip: usize,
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
            self.host.post(COMPOSE, self.strip, 0);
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
                self.host.post(COMPOSE, self.strip, 0);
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

/// One screen that is drawn on.
struct Strip {
    key: usize,
    cfg: Screen,
    pieces: Pieces,
    slots: Vec<Window>,
    tx: Sender<Ask>,
    /// The turn the screen's answer asks for.
    auto: u32,
    /// When the last picture was drawn, and whether another one waits for its turn.
    last: Option<Instant>,
    due: bool,
    test_until: Option<Instant>,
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
    /// Only the test picture, on this screen, then the end.
    test_only: Option<String>,
    said_tx: Sender<(String, Said)>,
    said_rx: Receiver<(String, Said)>,
    state: State,
    resting: bool,
    _display: Option<DisplayWatch>,
    _lock: Option<LockWatch>,
    _devices: Option<DeviceWatch>,
}

impl Host {
    fn add(&mut self, win: Win, cfg: Screen) {
        let key = self.next_key;
        self.next_key += 1;
        let (tx, rx) = channel();
        let said = self.said_tx.clone();
        let serial = cfg.serial.clone();
        let resend = Duration::from_millis(u64::from(cfg.resend));
        let port = device::Real(serial.clone());
        let spawned = std::thread::Builder::new()
            .name("usb-screen".into())
            .spawn(move || {
                device::run(port, rx, resend, |s| {
                    if said.send((serial.clone(), s)).is_ok() {
                        win.post(SAID, 0, 0);
                    }
                });
            });
        if let Err(e) = spawned {
            eprintln!("USB screen not started: {e}");
            return;
        }
        if self.resting {
            let _ = tx.send(Ask::Pause(true));
        }
        let auto = self.state.get(&cfg.serial).map_or(0, |s| s.turn);
        let mut strip = Strip {
            key,
            cfg,
            pieces: Vec::new(),
            slots: Vec::new(),
            tx,
            auto,
            last: None,
            due: false,
            test_until: None,
        };
        if self.test_only.is_some() {
            strip.test_until = Some(Instant::now() + TEST_FOR);
            win.set_timer(T_TEST, TEST_FOR.as_millis() as u32);
        } else {
            self.fill(win, &mut strip);
        }
        self.strips.push(strip);
        win.post(COMPOSE, key, 0);
    }

    /// Makes the strip's gadgets and their windows.
    fn fill(&mut self, win: Win, strip: &mut Strip) {
        strip.slots.clear();
        strip.pieces = pieces(&self.shared.kit, &strip.cfg, false);
        for piece in &strip.pieces {
            self.next_id += 1;
            let slot = Slot {
                id: self.next_id,
                strip: strip.key,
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
        if self.test_only.is_some() {
            return;
        }
        let all = UsbScreens::load();
        let mut strips = std::mem::take(&mut self.strips);
        strips.retain(|s| all.get(&s.cfg.serial).on);
        for s in &mut strips {
            let cfg = all.get(&s.cfg.serial);
            let refill = cfg.gadgets != s.cfg.gadgets;
            if cfg.resend != s.cfg.resend {
                let _ =
                    s.tx.send(Ask::Resend(Duration::from_millis(u64::from(cfg.resend))));
            }
            s.cfg = cfg;
            if refill {
                self.fill(win, s);
            }
            win.post(COMPOSE, s.key, 0);
        }
        self.strips = strips;
        for cfg in all.screens.iter().filter(|c| c.on) {
            if !self.strips.iter().any(|s| s.cfg.serial == cfg.serial) {
                self.add(win, cfg.clone());
            }
        }
        if self.strips.is_empty() {
            post_quit(0);
        }
    }

    fn compose(&mut self, win: Win, key: usize) {
        if self.resting {
            return;
        }
        let Some(s) = self.strips.iter_mut().find(|s| s.key == key) else {
            return;
        };
        let now = Instant::now();
        let testing = s.test_until.is_some_and(|t| t > now);
        let gap = Duration::from_millis(1000 / u64::from(s.cfg.rate.max(1)));
        if let Some(last) = s.last
            && now < last + gap
            && !testing
        {
            if !s.due {
                s.due = true;
                let wait = (last + gap - now).as_millis() as u32 + 1;
                win.set_timer(T_STRIP + key, wait);
            }
            return;
        }
        s.due = false;
        s.last = Some(now);
        let (w, h, degrees) = canvas(&s.cfg, s.auto);
        let kit = &self.shared.kit;
        let p = draw(kit, &s.cfg, &s.pieces, (w, h), testing);
        if let Some(j) = frame(kit, &s.cfg, &p, degrees) {
            let _ = s.tx.send(Ask::Frame(Arc::new(j)));
        }
    }

    fn rest(&mut self, win: Win) {
        // The test picture is asked for by hand: it is shown whatever the displays do.
        let asleep = !self.shared.display_on.get() || self.shared.live.locked.get();
        let resting = asleep && self.test_only.is_none();
        if self.resting == resting {
            return;
        }
        self.resting = resting;
        for s in &self.strips {
            let _ = s.tx.send(Ask::Pause(resting));
            if !resting {
                for w in &s.slots {
                    w.win().post(crate::frame::WAKE, 0, 0);
                }
                win.post(COMPOSE, s.key, 0);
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
                    seen.name = h.name();
                    seen.turn = h.turn();
                    if let Some(s) = self.strips.iter_mut().find(|s| s.cfg.serial == serial) {
                        s.auto = h.turn();
                        win.post(COMPOSE, s.key, 0);
                    }
                }
                Said::Showing => {
                    seen.status = match (self.test_only.is_some(), count) {
                        (true, _) => "Showing the test picture".into(),
                        (_, 1) => "Showing 1 gadget".into(),
                        (_, n) => format!("Showing {n} gadgets"),
                    };
                    seen.trouble = false;
                }
                Said::State(text, bad) => (seen.status, seen.trouble) = (text, bad),
            }
            changed |= *seen != before;
        }
        if changed && let Err(e) = self.state.save() {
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
                self._devices = watch(win);
                match self.test_only.clone() {
                    Some(serial) => {
                        let cfg = UsbScreens::load().get(&serial);
                        self.add(win, cfg);
                    }
                    None => self.reload(win),
                }
            }
            COMPOSE => self.compose(win, m.wparam),
            SAID => self.heard(win),
            WOKE => match m.wparam {
                0 => self.reload(win),
                1 => self.test(win),
                _ => {
                    for s in &self.strips {
                        let _ = s.tx.send(Ask::Devices);
                    }
                }
            },
            WM_TIMER if m.wparam == T_TEST => {
                win.kill_timer(T_TEST);
                if self.test_only.is_some() {
                    post_quit(0);
                } else {
                    for s in &mut self.strips {
                        s.test_until = None;
                        win.post(COMPOSE, s.key, 0);
                    }
                }
            }
            WM_TIMER if m.wparam >= T_STRIP => {
                win.kill_timer(m.wparam);
                if let Some(s) = self.strips.iter_mut().find(|s| s.key == m.wparam - T_STRIP) {
                    s.due = false;
                    s.last = None;
                }
                self.compose(win, m.wparam - T_STRIP);
            }
            WM_TIMER if m.wparam == crate::live::TIMER => {
                self.shared.live.tick(&self.shared, win);
            }
            crate::host::LIVE => self.shared.live.answered(win),
            crate::host::LIVE_LOOK => self.shared.live.tick(&self.shared, win),
            crate::host::PAUSED => {}
            _ if let Some(locked) = session::locked(&m) => {
                self.shared.live.locked.set(locked);
                self.rest(win);
            }
            WM_POWERBROADCAST => {
                if let Some(on) = display_on(&m) {
                    self.shared.display_on.set(on);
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

/// Raises the host's [`WOKE`] when the settings change, the test picture is asked for, or
/// USB devices come and go: a thread that waits for those events.
fn watch(win: Win) -> Option<DeviceWatch> {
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
    let wait = move || {
        while let Some(i) = wait_any(&[&changed, &test, &devices], None) {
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

/// Draws on the USB screens that are on, until none is. `test`: only the test picture on
/// that screen, for ten seconds (Settings' "Test picture" for one that is not on).
pub fn run(test: Option<String>) -> crow_win32::Result<()> {
    let only = if test.is_some() { ONLY_TEST } else { ONLY };
    let Some(_only) = Only::one(only, 3000) else {
        // One runs: it is told.
        let signal = if test.is_some() {
            usbscreen::TEST
        } else {
            usbscreen::CHANGED
        };
        Signal::raise_named(signal);
        return Ok(());
    };
    if test.is_none() && !UsbScreens::load().any_on() {
        return Ok(());
    }
    crow_ui::glass::load();
    let mut shared = Shared::new(Store::default())?;
    // Never on a display: nothing covers them.
    shared.hidden = true;
    let (said_tx, said_rx) = channel();
    let host = Host {
        shared: Rc::new(shared),
        slot_class: WindowClass::register(SLOT_CLASS)?,
        strips: Vec::new(),
        next_key: 0,
        next_id: 0,
        test_only: test,
        said_tx,
        said_rx,
        state: State::load(),
        resting: false,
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

/// Draws what a screen shows to a PNG, with made-up numbers, upright and darkened as set:
/// Settings' preview, and for review. `serial`: that screen's settings, else the first
/// one's (with `CROWSHELL_SNAPSHOT_USBSCREEN=demo`, the usual ones). `test`: the test
/// picture.
pub fn snapshot(out: &str, serial: Option<&str>, test: bool) -> crow_win32::Result<()> {
    let demo = std::env::var("CROWSHELL_SNAPSHOT_USBSCREEN").is_ok_and(|v| v == "demo");
    let all = if demo {
        UsbScreens::default()
    } else {
        UsbScreens::load()
    };
    let cfg = match serial {
        Some(s) => all.get(s),
        None => all
            .screens
            .first()
            .cloned()
            .unwrap_or_else(|| Screen::new("demo")),
    };
    let kit = Kit::new()?;
    let auto = State::load().get(&cfg.serial).map_or(0, |s| s.turn);
    let (w, h, _) = canvas(&cfg, auto);
    let p = draw(&kit, &cfg, &pieces(&kit, &cfg, true), (w, h), test);
    kit.r.save(&p, out)?;
    println!("USB screen snapshot {out}");
    Ok(())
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
        assert_eq!(canvas(&cfg, 0), (1920, 462, 0));
        assert_eq!(canvas(&cfg, 180), (1920, 462, 180));
        cfg.short = false;
        assert_eq!(canvas(&cfg, 180), (1920, 480, 180));
        cfg.turn = Some(90);
        assert_eq!(canvas(&cfg, 180), (480, 1920, 90));
        cfg.turn = Some(0);
        assert_eq!(canvas(&cfg, 180), (1920, 480, 0));
    }

    #[test]
    fn strips_become_pictures_the_screen_takes() {
        let _com = crow_win32::com::init_sta();
        let kit = Kit::new().unwrap();
        let mut cfg = Screen::new("x");
        cfg.brightness = 50;
        let pieces = pieces(&kit, &cfg, true);
        assert_eq!(pieces.len(), cfg.gadgets.len());
        let (w, h, degrees) = canvas(&cfg, 180);
        let p = draw(&kit, &cfg, &pieces, (w, h), false);
        assert_eq!((p.width, p.height), (1920, 462));
        // Half as bright: nothing brighter than half.
        assert!(p.data.chunks(4).all(|c| c[..3].iter().all(|v| *v <= 128)));
        let j = frame(&kit, &cfg, &p, degrees).unwrap();
        assert!(j.len() <= CAP && j.starts_with(&[0xFF, 0xD8]));
        let t = draw(&kit, &cfg, &pieces, (480, 1920), true);
        let j = frame(&kit, &cfg, &t, 90).unwrap();
        assert!(j.len() <= CAP);
    }
}
