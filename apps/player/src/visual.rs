//! The visualizations: a window within the Player's, drawn by the graphics card on a thread
//! of its own, which sleeps when there is nothing to hear or see. Films play in the same
//! window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crow_render::stage::{Draw, Gpu, Shader, Stage, UNIFORMS};
use crow_render::{Pixels, Result};
use crow_win32::msg::*;
use crow_win32::{Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions};

use crate::engine::Shared;
use crate::spectrum::{BARS, Spectrum};

pub const KINDS: [&str; 3] = ["Bars", "Alchemy", "Strings"];
/// Posted to the Player when the mouse does something over the picture.
pub const MOUSE: u32 = WM_APP + 90;
pub const MOVED: usize = 0;
pub const CLICKED: usize = 1;
pub const TWICE: usize = 2;
pub const RIGHT: usize = 3;

const CLASS: &str = "CrowShell.Player.Screen";

struct Screen {
    owner: Hwnd,
    /// Where the mouse was: it counts as moved only when it did.
    last: (i32, i32),
}

impl WindowHandler for Screen {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        let say = |what| {
            self.owner.post(MOUSE, what, 0);
        };
        match m.id {
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => win.paint(|| ()),
            WM_MOUSEMOVE => {
                if std::mem::replace(&mut self.last, m.point()) != m.point() {
                    say(MOVED);
                }
            }
            WM_LBUTTONUP => say(CLICKED),
            WM_LBUTTONDBLCLK => say(TWICE),
            WM_RBUTTONUP => say(RIGHT),
            _ => return None,
        }
        Some(0)
    }
}

struct State {
    /// Drawn at all.
    seen: AtomicBool,
    kind: AtomicU32,
    end: AtomicBool,
}

/// Left, top, right and bottom, in pixels.
pub type Edges = (i32, i32, i32, i32);

/// What pictures are drawn with, and how large.
type Drawn = (std::rc::Rc<Gpu>, Shader, Stage, (u32, u32));

/// The window and its thread.
pub struct Visual {
    window: Window,
    state: Arc<State>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn shader(gpu: &Gpu) -> Result<Shader> {
    gpu.shader(include_str!("visual.hlsl"), &[])
}

/// Draws one picture of a kind.
fn draw(stage: &mut Stage, shader: &Shader, kind: u32, t: f32, s: &Spectrum, samples: &[f32]) {
    let mut u = [0.0f32; UNIFORMS];
    let size = stage.size();
    u[0] = t;
    u[1] = size.0 as f32 / size.1.max(1) as f32;
    u[2] = s.bass;
    u[3] = kind as f32;
    u[4..4 + BARS].copy_from_slice(&s.bars);
    // From where the sound rises through nothing, so it stands still.
    let room = samples.len().saturating_sub(512);
    let from = (1..room)
        .find(|&i| samples[i - 1] <= 0.0 && samples[i] > 0.0)
        .unwrap_or(0);
    for i in 0..128 {
        u[68 + i] = samples.get(from + i * 4).copied().unwrap_or(0.0);
    }
    let d = Draw {
        uniforms: &u,
        ..Default::default()
    };
    stage.draw(None, |s| s.draw(shader, &d));
}

impl Visual {
    pub fn new(owner: Win, shared: Arc<Shared>) -> crow_win32::Result<Self> {
        let class = WindowClass::register_with(CLASS, true)?;
        let opts = WindowOptions {
            title: String::new(),
            kind: WindowKind::Child {
                parent: owner.hwnd(),
            },
            width_dips: 16.0,
            height_dips: 16.0,
            no_redirection_bitmap: false,
        };
        let screen = Screen {
            owner: owner.hwnd(),
            last: (-1, -1),
        };
        let window = Window::create(&class, &opts, Box::new(screen))?;
        let state = Arc::new(State {
            seen: AtomicBool::new(false),
            kind: AtomicU32::new(0),
            end: AtomicBool::new(false),
        });
        let (win, its) = (window.win(), state.clone());
        let thread = std::thread::Builder::new()
            .name("picture".into())
            .spawn(move || {
                if let Err(e) = work(win, &its, &shared) {
                    eprintln!("visualization: {e}");
                }
            });
        Ok(Self {
            window,
            state,
            thread: thread.ok(),
        })
    }

    pub fn win(&self) -> Win {
        self.window.win()
    }

    pub fn set_kind(&self, kind: usize) {
        self.state.kind.store(kind as u32, Relaxed);
        self.wake();
    }

    /// There is something new to draw.
    pub fn wake(&self) {
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }

    /// Shows the window at a place in the Player's (pixels), or hides it. `draws`: the
    /// visualization is drawn (not while a film plays there).
    pub fn place(&self, at: Option<Edges>, draws: bool) {
        match at {
            Some((l, t, r, b)) => {
                self.win().set_rect_px(l, t, r, b);
                self.window.show();
            }
            None => self.win().hide(),
        }
        self.state.seen.store(at.is_some() && draws, Relaxed);
        self.wake();
    }
}

impl Drop for Visual {
    fn drop(&mut self) {
        self.state.end.store(true, Relaxed);
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn work(win: Win, state: &State, shared: &Shared) -> Result<()> {
    let began = Instant::now();
    let mut last = began;
    let mut spectrum = Spectrum::default();
    // Made when it is first needed, and let go of when it is not seen.
    let mut drawn: Option<Drawn> = None;
    // The time of the pictures goes on only while something sounds.
    let mut t = 0.0f32;
    loop {
        if state.end.load(Relaxed) {
            return Ok(());
        }
        if !state.seen.load(Relaxed) {
            drawn = None;
            std::thread::park();
            last = Instant::now();
            continue;
        }
        let size = win.client_size_px();
        if size.0 < 2 || size.1 < 2 {
            std::thread::park_timeout(Duration::from_millis(200));
            continue;
        }
        let made = match drawn.take() {
            Some(d) if d.3 == size => d,
            old => {
                let (gpu, shader) = match old {
                    Some((g, s, stage, _)) => {
                        drop(stage);
                        (g, s)
                    }
                    None => {
                        let g = Gpu::new()?;
                        let s = shader(&g)?;
                        (g, s)
                    }
                };
                let stage = Stage::window(&gpu, win, 1.0)?;
                (gpu, shader, stage, size)
            }
        };
        let (_, shader, stage, _) = drawn.insert(made);
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().min(0.1);
        last = now;
        let playing = shared.playing.load(Relaxed);
        let samples = match playing {
            true => shared.heard(),
            false => Vec::new(),
        };
        if playing {
            t += dt;
        }
        spectrum.look(&samples, shared.rate.load(Relaxed), dt);
        let kind = state.kind.load(Relaxed);
        draw(stage, shader, kind, t, &spectrum, &samples);
        stage.show(1)?;
        if now.elapsed() < Duration::from_millis(3) {
            // It is not seen on any display: no hurry.
            std::thread::sleep(Duration::from_millis(12));
        }
        if !playing && spectrum.still() {
            std::thread::park();
            last = Instant::now();
        }
    }
}

/// A picture as it looks in the middle of a song (snapshots).
pub fn picture(kind: usize, size: (u32, u32)) -> Result<Pixels> {
    let gpu = Gpu::new()?;
    let mut stage = Stage::picture(&gpu, size)?;
    let mut s = Spectrum::default();
    for (i, b) in s.bars.iter_mut().enumerate() {
        let x = i as f32;
        *b = (0.80 - x * 0.007 + 0.16 * (x * 0.9).sin() * (x * 0.37).cos()).clamp(0.05, 1.0);
    }
    s.bass = 0.62;
    let samples: Vec<f32> = (0..2048)
        .map(|i| {
            let x = i as f32 / 2048.0 * std::f32::consts::TAU;
            0.45 * (x * 9.0).sin() + 0.18 * (x * 31.0).sin()
        })
        .collect();
    draw(&mut stage, &shader(&gpu)?, kind as u32, 37.0, &s, &samples);
    stage.pixels()
}
