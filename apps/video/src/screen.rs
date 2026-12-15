//! The picture: a child window over the film's part of Video's window, drawn by the graphics
//! card on a thread of its own (`crow_render::video`). The thread shows each decoded picture
//! when the clock comes to it, drops those that are late, and draws the app's layers (the
//! controls, subtitles) over it. It sleeps while nothing plays and lets go of what it drew
//! with while the window is minimized. Clicks go through the window to Video's own.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crow_render::Pixels;
use crow_render::video::{Layer, Look, Scene, Screen, VideoDevice};
use crow_win32::msg::*;
use crow_win32::{Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

use crate::engine::{Pic, Picture, Shared, Signal};
use crate::layout::{self, Source, View};

const CLASS: &str = "CrowShell.Video.Picture";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The graphics card, made once for the program: FFmpeg decodes on it and the screen draws
/// with it.
pub fn device() -> Option<Arc<VideoDevice>> {
    static DEVICE: OnceLock<Option<Arc<VideoDevice>>> = OnceLock::new();
    DEVICE
        .get_or_init(|| {
            VideoDevice::new()
                .inspect_err(|e| eprintln!("graphics device: {e}"))
                .ok()
        })
        .clone()
}

/// A layer that is shown only from one time of the film to another.
#[derive(Clone)]
pub struct Timed {
    pub layer: Layer,
    pub from: f64,
    pub to: f64,
}

/// What the window's thread tells the screen's.
#[derive(Default)]
struct Wishes {
    engine: Option<Arc<Shared>>,
    view: View,
    look: Look,
    /// Always there (the controls).
    layers: Vec<Layer>,
    /// By the film's time (subtitles).
    timed: Vec<Timed>,
    snapshot: Option<Sender<Result<Pixels, String>>>,
}

/// What the screen shows now.
#[derive(Clone, Copy, Default)]
pub struct Shown {
    /// The picture's time.
    pub pts: Option<f64>,
    pub hdr: bool,
}

struct State {
    signal: Arc<Signal>,
    wishes: Mutex<Wishes>,
    shown: Mutex<Shown>,
    hidden: AtomicBool,
    end: AtomicBool,
    redraw: AtomicBool,
    /// Pictures drawn, for measuring.
    frames: AtomicU64,
}

struct Child;

impl WindowHandler for Child {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            // The mouse is Video's window's: everything it does there goes to it.
            WM_NCHITTEST => return Some(-1), // HTTRANSPARENT
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => win.paint(|| ()),
            _ => return None,
        }
        Some(0)
    }
}

/// The window and its thread.
pub struct ScreenView {
    window: Window,
    state: Arc<State>,
    thread: Option<std::thread::JoinHandle<()>>,
    placed: Option<(i32, i32, i32, i32)>,
}

impl ScreenView {
    pub fn new(owner: Win) -> crow_win32::Result<Self> {
        let class = WindowClass::register(CLASS)?;
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::Child {
                parent: owner.hwnd(),
            },
            width_dips: 16.0,
            height_dips: 16.0,
            no_redirection_bitmap: false,
        };
        let window = Window::create(&class, &opts, Box::new(Child))?;
        let state = Arc::new(State {
            signal: Arc::new(Signal::default()),
            wishes: Mutex::new(Wishes::default()),
            shown: Mutex::new(Shown::default()),
            hidden: AtomicBool::new(true),
            end: AtomicBool::new(false),
            redraw: AtomicBool::new(true),
            frames: AtomicU64::new(0),
        });
        let (win, its) = (window.win(), state.clone());
        let thread = std::thread::Builder::new()
            .name("film screen".into())
            .spawn(move || run(win, &its))
            .ok();
        Ok(Self {
            window,
            state,
            thread,
            placed: None,
        })
    }

    /// What wakes the screen's thread.
    pub fn signal(&self) -> Arc<Signal> {
        self.state.signal.clone()
    }

    fn wake(&self) {
        self.state.redraw.store(true, Relaxed);
        self.state.signal.wake();
    }

    /// The film it shows (none: black).
    pub fn attach(&self, engine: Option<Arc<Shared>>) {
        lock(&self.state.wishes).engine = engine;
        *lock(&self.state.shown) = Shown::default();
        self.wake();
    }

    pub fn set_view(&self, view: View, look: Look) {
        let mut w = lock(&self.state.wishes);
        if w.view != view || w.look != look {
            w.view = view;
            w.look = look;
            drop(w);
            self.wake();
        }
    }

    pub fn set_layers(&self, layers: Vec<Layer>, timed: Vec<Timed>) {
        let mut w = lock(&self.state.wishes);
        w.layers = layers;
        w.timed = timed;
        drop(w);
        self.wake();
    }

    /// The picture as it is now, at its size: answered on the channel.
    pub fn snapshot(&self) -> std::sync::mpsc::Receiver<Result<Pixels, String>> {
        let (tx, rx) = channel();
        lock(&self.state.wishes).snapshot = Some(tx);
        self.wake();
        rx
    }

    pub fn shown(&self) -> Shown {
        *lock(&self.state.shown)
    }

    pub fn frames(&self) -> u64 {
        self.state.frames.load(Relaxed)
    }

    /// Puts the window at a place in Video's (pixels), or hides it.
    pub fn place(&mut self, at: Option<(i32, i32, i32, i32)>) {
        if at == self.placed {
            return;
        }
        self.placed = at;
        match at {
            Some((l, t, r, b)) => {
                self.window.win().set_rect_px(l, t, r, b);
                self.window.win().set_visible(true);
            }
            None => self.window.win().hide(),
        }
        self.state.hidden.store(at.is_none(), Relaxed);
        self.wake();
    }

    /// Video's window was minimized: nothing is kept for drawing.
    pub fn minimized(&mut self) {
        self.placed = None;
        self.state.hidden.store(true, Relaxed);
        self.wake();
    }
}

impl Drop for ScreenView {
    fn drop(&mut self) {
        self.state.end.store(true, Relaxed);
        self.state.signal.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Pictures are shown this much before their time: they are seen at the next refresh.
const EARLY: f64 = 0.004;

fn run(win: Win, state: &State) {
    let _com = crow_win32::com::init_mta();
    let mut screen: Option<Screen> = None;
    let mut current: Option<Picture> = None;
    let mut ended: Option<u64> = None;
    let mut video_done: Option<u64> = None;
    loop {
        if state.end.load(Relaxed) {
            return;
        }
        // Minimized: nothing is kept for drawing, but the pictures go on (and the film ends).
        let hidden = state.hidden.load(Relaxed);
        if hidden && let Some(mut s) = screen.take() {
            s.release();
        }
        let (engine, view, look, snapshot) = {
            let mut w = lock(&state.wishes);
            (w.engine.clone(), w.view, w.look, w.snapshot.take())
        };
        if engine.is_none() {
            current = None;
        }
        let mut redraw = state.redraw.swap(false, Relaxed);
        let mut wait: Option<f64> = None;
        if let Some(e) = &engine {
            let serial = e.serial.load(Relaxed);
            let paused = e.paused.load(Relaxed);
            let step = e.step.swap(false, Relaxed);
            let now = e.video_clock();
            let running = e.clock.running() && !paused;
            let mut took = 0;
            loop {
                let front = e.pictures.front(|p| {
                    p.map(|p| match p {
                        Pic::Frame(f) => (f.serial, Some(f.pts)),
                        Pic::End(s) => (*s, None),
                    })
                });
                let Some((s, pts)) = front else { break };
                if s < serial {
                    e.pictures.try_pop();
                    continue;
                }
                let Some(pts) = pts else {
                    e.pictures.try_pop();
                    video_done = Some(serial);
                    continue;
                };
                let fresh = current.as_ref().is_none_or(|c| c.serial != serial);
                let due = running && pts <= now + EARLY;
                if !(fresh || due || (step && took == 0)) {
                    if running {
                        wait = Some(pts - now);
                    }
                    break;
                }
                let Some(Pic::Frame(p)) = e.pictures.try_pop() else {
                    break;
                };
                if took > 0 {
                    e.dropped.fetch_add(1, Relaxed);
                }
                took += 1;
                if fresh {
                    video_done = None;
                    ended = None;
                    if !e.clock.running() {
                        // Held where the seek went; the sound starts it from here.
                        e.clock.set(
                            p.pts
                                - if e.audible.load(Relaxed) {
                                    e.audio_delay()
                                } else {
                                    0.0
                                },
                            false,
                        );
                    }
                    if !e.audible.load(Relaxed) && !paused {
                        e.clock.set(p.pts, true);
                    }
                    e.tell_shown();
                }
                if step {
                    e.clock.set(p.pts, false);
                }
                current = Some(p);
                redraw = true;
                if fresh || step {
                    break;
                }
            }
            if took > 0 {
                e.shown.fetch_add(1, Relaxed);
            }
            // The end: the last picture's time has come, and the sound's.
            let pictures_done = e.opened().is_some_and(|o| o.video.is_none())
                || video_done == Some(serial)
                    && current
                        .as_ref()
                        .is_none_or(|c| c.pts + c.duration <= now + EARLY);
            let sound_done = !e.audible.load(Relaxed) || e.audio_done.load(Relaxed);
            if e.opened().is_some()
                && pictures_done
                && sound_done
                && ended != Some(serial)
                && !paused
            {
                ended = Some(serial);
                e.ended();
            }
            if video_done == Some(serial)
                && !paused
                && wait.is_none()
                && let Some(c) = &current
                && c.pts + c.duration > now
            {
                wait = Some(c.pts + c.duration - now);
            }
            // A film without sound runs on the PC's clock from the first picture.
            if !e.audible.load(Relaxed) && !paused && !e.clock.running() && current.is_some() {
                let at = e.clock.now();
                e.clock.set(at, true);
            }
            if wait.is_some() {
                wait = wait.map(|w| (w / e.clock.speed().max(0.01)).max(0.0));
            }
        }
        // Subtitles that come or go before the next picture.
        let timed_next = {
            let w = lock(&state.wishes);
            let at = current.as_ref().map(|c| c.pts);
            match (at, engine.as_ref()) {
                (Some(_), Some(e)) if !e.paused.load(Relaxed) && e.clock.running() => {
                    let now = e.video_clock();
                    w.timed
                        .iter()
                        .flat_map(|t| [t.from, t.to])
                        .filter(|&b| b > now)
                        .map(|b| (b - now) / e.clock.speed().max(0.01))
                        .fold(None, |m: Option<f64>, d| Some(m.map_or(d, |m| m.min(d))))
                }
                _ => None,
            }
        };
        if let Some(t) = timed_next {
            wait = Some(wait.map_or(t, |w| w.min(t)));
            if t <= 0.0 {
                redraw = true;
            }
        }
        if hidden {
            if let Some(tx) = snapshot {
                let _ = tx.send(Err("The window is minimized.".to_string()));
            }
            match wait {
                Some(w) => sleep(&state.signal, w),
                None => state.signal.wait(None),
            }
            continue;
        }
        if screen.is_none() {
            screen = crate::screen::device().and_then(|d| {
                Screen::new(&d, Some(win))
                    .inspect_err(|e| eprintln!("screen: {e}"))
                    .ok()
            });
            redraw = true;
        }
        let Some(s) = screen.as_mut() else {
            state.signal.wait(None);
            continue;
        };
        if let Some(tx) = snapshot {
            let r = match &current {
                Some(c) => {
                    let (w, h) = natural(&c.frame, &view);
                    let mut l = look;
                    let src = source(&c.frame, &engine);
                    let (_, crop, turn) = layout::fit((w as f32, h as f32), &src, &view);
                    l.crop = crop;
                    l.turn = turn;
                    let (w, h) = if turn % 2 == 1 { (h, w) } else { (w, h) };
                    s.picture(&c.frame, &l, (w, h)).map_err(|e| e.message())
                }
                None => Err("There is no picture yet.".to_string()),
            };
            let _ = tx.send(r);
        }
        if redraw {
            let (w, h) = win.client_size_px();
            let mut l = look;
            if let Some(c) = &current {
                let src = source(&c.frame, &engine);
                let (dest, crop, turn) = layout::fit((w as f32, h as f32), &src, &view);
                l.dest = dest;
                l.crop = crop;
                l.turn = turn;
                let mut shown = lock(&state.shown);
                *shown = Shown {
                    pts: Some(c.pts),
                    hdr: c.frame.colors().transfer
                        == crow_render::ffmpeg::color::AVCOL_TRC_SMPTE2084
                        || c.frame.colors().transfer
                            == crow_render::ffmpeg::color::AVCOL_TRC_ARIB_STD_B67,
                };
            }
            let layers: Vec<Layer> = {
                let w = lock(&state.wishes);
                let at = current.as_ref().map(|c| c.pts);
                let mut all: Vec<Layer> = match at {
                    Some(at) => w
                        .timed
                        .iter()
                        .filter(|t| t.from <= at + EARLY && at < t.to)
                        .map(|t| t.layer.clone())
                        .collect(),
                    None => Vec::new(),
                };
                all.extend(w.layers.iter().cloned());
                all
            };
            s.wait(100);
            let scene = Scene {
                frame: current.as_ref().map(|c| &c.frame),
                look: l,
                layers: &layers,
            };
            match s.show(&scene) {
                Ok(()) => {
                    state.frames.fetch_add(1, Relaxed);
                }
                Err(e) => {
                    eprintln!("showing: {e}");
                    // The device was lost: made again next time.
                    screen = None;
                }
            }
        }
        match wait {
            Some(w) => sleep(&state.signal, w),
            None => state.signal.wait(None),
        }
    }
}

/// Sleeps `seconds`, or until woken: the last part precisely.
fn sleep(signal: &Signal, seconds: f64) {
    let until = Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, 1.0));
    let coarse = seconds - 0.020;
    if coarse > 0.0 {
        signal.wait(Some(Duration::from_secs_f64(coarse)));
    }
    let left = until.saturating_duration_since(Instant::now());
    if !left.is_zero() && left < Duration::from_millis(25) {
        std::thread::sleep(left);
    }
}

/// The picture's own size, as it is seen (its pixels' shape).
fn natural(f: &crow_render::ffmpeg::Frame, view: &View) -> (u32, u32) {
    let (w, h) = (f.width().max(1), f.height().max(1));
    let sar = f.sar().map_or(1.0, |(n, d)| n as f32 / d as f32);
    let dar = match view.aspect {
        layout::Aspect::Ratio(r) => r,
        _ => w as f32 * sar / h as f32,
    };
    (((h as f32 * dar).round() as u32).max(1), h)
}

fn source(f: &crow_render::ffmpeg::Frame, engine: &Option<Arc<Shared>>) -> Source {
    let turn = engine
        .as_ref()
        .and_then(|e| e.opened())
        .and_then(|o| o.stream(o.video).map(|s| layout::quarter_turns(s.rotation)))
        .unwrap_or(0);
    Source {
        width: f.width(),
        height: f.height(),
        sar: f.sar(),
        turn,
    }
}
