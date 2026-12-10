//! What the music looks like: bars, a ring around the cover, a wave, dots, and a strip along
//! the bottom of the display, of everything this PC plays.
//!
//! The gadget's own window only takes the mouse. The picture is a second window right over
//! it, which the graphics card draws and the window manager composes
//! ([`crow_render::Composed`]), from a thread of its own. That thread sleeps, without any
//! timer, while nothing plays (Windows tells it when an app begins to) and while nobody can
//! see the gadget; while an app keeps a silent stream open it looks once a second whether it
//! still is.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crow_render::{Canvas, Color, Image, Paint, Pixels, Rect};
use crow_theme::FONT_DISPLAY;
use crow_win32::loopback::{self, Ear};
use crow_win32::media::{Media, NowPlaying};
use crow_win32::{Win, monitor};

use crate::gadget::{Cx, Gadget, Grab, Kit, Look, Seen, TOLD, black, white};
use crate::moving::{Brush, Moving, Spot};
use crate::options::Control;
use crate::spectrum::{Manner, Spectrum};
use crate::store::Opts;
use crate::style::{self, Ink, color, face, parse_color};

/// The thread began to draw, or stopped.
const BEGAN: u32 = TOLD;
const STOPPED: u32 = TOLD + 1;
/// Another song.
const SONG: u32 = TOLD + 2;

const T_LOOK: usize = 1;
/// How often it looks whether the gadget can be seen, while it draws, and while it cannot.
const LOOK_MS: u32 = 1500;
const COVERED_MS: u32 = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Design {
    #[default]
    Bars,
    Mirror,
    Circle,
    Wave,
    Dots,
    Stage,
    Edge,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Colors {
    #[default]
    Own,
    Cover,
    Rainbow,
}

/// How it looks: what drawing needs, copied to the thread.
#[derive(Clone, Debug)]
struct Setup {
    design: Design,
    size: (f32, f32),
    manner: Manner,
    colors: Colors,
    color: Color,
    fade: Option<Color>,
    /// The cover's colors, when it has one.
    covers: Option<(Color, Color)>,
    font: Opts,
    /// Frames a second; 0: as many as the display shows.
    fps: u32,
    /// Nothing is drawn when nothing sounds.
    hide: bool,
    title: String,
    artist: String,
    spot: Spot,
    /// It is light behind it, and the color is nobody's choice.
    dark: bool,
}

impl Setup {
    fn read(opts: &Opts) -> Self {
        let design = match opts.get("design") {
            Some("mirror") => Design::Mirror,
            Some("circle") => Design::Circle,
            Some("wave") => Design::Wave,
            Some("dots") => Design::Dots,
            Some("stage") => Design::Stage,
            Some("edge") => Design::Edge,
            _ => Design::Bars,
        };
        let usual = design.usual();
        let n = |key: &str, usual: f32| opts.number(key).unwrap_or(usual);
        let size = (
            n("w", usual.0.0).clamp(120.0, 8000.0),
            n("h", usual.0.1).clamp(48.0, 1200.0),
        );
        Self {
            design,
            size,
            manner: Manner {
                count: (n("count", usual.1) as usize).clamp(8, 200),
                range: (
                    n("low", 40.0).clamp(20.0, 2000.0),
                    n("high", 14_000.0).clamp(2500.0, 20_000.0),
                ),
                gain: (n("gain", 100.0) / 100.0).clamp(0.2, 4.0),
                smooth: (n("smooth", usual.2) / 100.0).clamp(0.0, 1.0),
                weight: (n("weight_of", 100.0) / 100.0).clamp(0.2, 4.0),
            },
            colors: match opts.get("colors") {
                Some("cover") => Colors::Cover,
                Some("rainbow") => Colors::Rainbow,
                _ => Colors::Own,
            },
            color: color(opts, "color", "white"),
            fade: opts.get("fade").and_then(parse_color),
            covers: None,
            font: opts.clone(),
            fps: match opts.get("fps") {
                Some("30") => 30,
                Some("display") => 0,
                _ => 60,
            },
            hide: opts.is_on("hide", true),
            title: String::new(),
            artist: String::new(),
            spot: Spot::default(),
            dark: false,
        }
    }

    /// The colors of the bars' tops and feet.
    fn ends(&self) -> (Color, Color) {
        match (self.colors, self.covers) {
            (Colors::Cover, Some(c)) => c,
            _ => (self.main(), self.fade.unwrap_or(self.main())),
        }
    }

    fn main(&self) -> Color {
        match self.dark {
            true => Color::rgba(26, 28, 34, 1.0),
            false => self.color,
        }
    }

    /// What stands out from it, for shadows.
    fn other(&self, a: f32) -> Color {
        if self.dark { white(a) } else { black(a) }
    }

    fn rainbow(&self) -> bool {
        self.colors == Colors::Rainbow
    }
}

impl Design {
    /// Size, bars and smoothness, when the user did not say.
    fn usual(self) -> ((f32, f32), f32, f32) {
        match self {
            Design::Bars => ((460.0, 130.0), 46.0, 35.0),
            Design::Mirror => ((460.0, 150.0), 58.0, 45.0),
            Design::Circle => ((320.0, 320.0), 72.0, 50.0),
            Design::Wave => ((520.0, 130.0), 40.0, 80.0),
            Design::Dots => ((440.0, 132.0), 32.0, 30.0),
            Design::Stage => ((600.0, 250.0), 60.0, 40.0),
            Design::Edge => ((1200.0, 120.0), 110.0, 45.0),
        }
    }

    fn wants_song(self, s: &Setup) -> bool {
        matches!(self, Design::Circle | Design::Stage) || s.colors == Colors::Cover
    }
}

/// What the gadget and its thread share.
struct State {
    seen: AtomicBool,
    /// It looks different now.
    changed: AtomicBool,
    setup: Mutex<Setup>,
    cover: Mutex<Option<Arc<Pixels>>>,
}

impl State {
    fn setup(&self) -> std::sync::MutexGuard<'_, Setup> {
        self.setup
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What draws it on the desktop.
struct Live {
    state: Arc<State>,
    moving: Moving,
}

impl Live {
    fn start(owner: Win, state: Arc<State>) -> crow_win32::Result<Self> {
        let its = state.clone();
        let moving = Moving::start(owner, move |picture, end| run(picture, owner, &its, end))?;
        Ok(Self { state, moving })
    }

    fn wake(&self) {
        self.moving.wake();
    }
}

/// One picture.
struct Now<'a> {
    s: &'a Spectrum,
    /// Seconds since it began.
    t: f32,
    cover: Option<&'a Image>,
    /// How much of it is there (it fades in and out).
    alpha: f32,
}

/// Made-up music, for pictures and measuring.
fn made_up(t: f32, n: usize) -> Vec<f32> {
    let rate = loopback::RATE as f32;
    (0..n)
        .map(|i| {
            let t = t + i as f32 / rate;
            let beat = (1.0 - (t * 2.0).fract()).powi(6);
            let tone = |hz: f32, a: f32| (t * hz * core::f32::consts::TAU).sin() * a;
            let mut v = tone(52.0, 0.5 * beat) + tone(104.0, 0.16 * beat);
            for (k, hz) in [196.0, 247.0, 330.0, 494.0, 660.0, 988.0, 1480.0]
                .iter()
                .enumerate()
            {
                let a = 0.11 * (0.5 + 0.5 * (t * (1.1 + k as f32 * 0.37) + k as f32).sin());
                v += tone(*hz, a) + tone(hz * 3.01, a * 0.4) + tone(hz * 6.97, a * 0.2);
            }
            let hiss = ((i as f32 * 12.9898 + t * 78.2).sin() * 43_758.547).fract();
            v * 0.6 + hiss * 0.03 * (0.4 + beat)
        })
        .collect()
}

/// The thread: listens and draws, or sleeps.
fn run(picture: Win, owner: Win, state: &State, end: &AtomicBool) -> crow_win32::Result<()> {
    let demo = std::env::var_os("CROWSHELL_VISUAL_DEMO").is_some();
    // Some seconds of music that is made once.
    let tape = match demo {
        true => made_up(0.0, 4 * loopback::RATE as usize),
        false => Vec::new(),
    };
    let mut on_tape = 0;
    let mut ear = Ear::new()?;
    let mut s = Spectrum::default();
    let mut samples = Vec::new();
    let mut brush = Brush::default();
    let mut cover: Option<(Arc<Pixels>, Image)> = None;
    let began = Instant::now();
    let mut last = began;
    // When something sounded last.
    let mut heard: Option<Instant> = None;
    let mut alpha = 0.0f32;
    let mut drawing = false;
    loop {
        if end.load(SeqCst) {
            return Ok(());
        }
        ear.refresh();
        if !state.seen.load(SeqCst) {
            ear.close();
            brush.drop();
            drawing = false;
            std::thread::park();
            last = Instant::now();
            continue;
        }
        let setup = state.setup().clone();
        let changed = state.changed.swap(false, SeqCst);
        let resting = s.still() && (!setup.hide || alpha <= 0.0);
        if !drawing || resting {
            // Asleep, until something sounds.
            let plays = demo || ear.anyone() && ear.peak() > 1e-4;
            if !plays && heard.is_none_or(|h| h.elapsed() > Duration::from_secs(3)) {
                if drawing {
                    ear.close();
                    drawing = false;
                    owner.post(STOPPED, 0, 0);
                }
                if setup.hide {
                    brush.drop();
                } else if changed || !brush.is_made() {
                    // The picture at rest.
                    s.look(&setup.manner, loopback::RATE, 0.01);
                    let now = Now {
                        s: &s,
                        t: 0.0,
                        cover: cover.as_ref().map(|c| &c.1),
                        alpha: 1.0,
                    };
                    brush.show(picture, setup.spot, |c, kit| paint(c, kit, &setup, &now))?;
                }
                if ear.anyone() {
                    std::thread::park_timeout(Duration::from_secs(1));
                } else {
                    std::thread::park();
                }
                last = Instant::now();
                continue;
            }
            if !drawing {
                drawing = true;
                heard = Some(Instant::now());
                owner.post(BEGAN, 0, 0);
            }
        }
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().clamp(0.0005, 0.1);
        last = now;
        samples.clear();
        let mut loud = false;
        if demo {
            let n = (dt * loopback::RATE as f32) as usize;
            samples.extend(tape.iter().cycle().skip(on_tape).take(n));
            on_tape = (on_tape + n) % tape.len();
            loud = true;
        } else if ear.open().is_ok() {
            loud = ear.read(&mut samples).unwrap_or(false);
            if !loud && heard.is_none_or(|h| now - h > Duration::from_millis(60)) {
                // Nothing plays: no news is silence.
                samples.resize((dt * loopback::RATE as f32) as usize, 0.0);
            }
        }
        if loud {
            heard = Some(now);
        }
        s.hear(&samples);
        s.look(&setup.manner, loopback::RATE, dt);
        let there = !setup.hide || heard.is_some_and(|h| h.elapsed() < Duration::from_secs(2));
        let step = dt / if there { 0.35 } else { 0.8 };
        alpha = (alpha + if there { step } else { -step }).clamp(0.0, 1.0);
        let wanted = state.cover.lock().ok().and_then(|c| c.clone());
        let same = match (&wanted, &cover) {
            (Some(a), Some((b, _))) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same && let Some(kit) = brush.kit() {
            cover = wanted.and_then(|p| {
                let i = kit.r.image_from_pixels(&p, 96.0).ok()?;
                Some((p, i))
            });
        }
        let shown = Now {
            s: &s,
            t: (now - began).as_secs_f32(),
            cover: cover.as_ref().map(|c| &c.1),
            alpha,
        };
        if let Err(e) = brush.show(picture, setup.spot, |c, kit| paint(c, kit, &setup, &shown)) {
            eprintln!("visualizer: {e}");
            std::thread::sleep(Duration::from_secs(1));
        }
        let fps = match setup.fps {
            0 => monitor::refresh_rate().clamp(30, 360),
            n => n,
        };
        let next = now + Duration::from_secs_f32(1.0 / fps as f32);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// A color of the rainbow, `t` from 0 to 1.
fn rainbow(t: f32) -> Color {
    let k = |shift: f32| 0.5 + 0.5 * (core::f32::consts::TAU * (t * 0.85 + shift)).cos();
    Color {
        r: 0.25 + 0.75 * k(0.0),
        g: 0.25 + 0.75 * k(0.67),
        b: 0.25 + 0.75 * k(0.33),
        a: 1.0,
    }
}

fn mixed(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (a.resolved(), b.resolved());
    let k = |x: f32, y: f32| x + (y - x) * t;
    Color {
        r: k(a.r, b.r),
        g: k(a.g, b.g),
        b: k(a.b, b.b),
        a: k(a.a, b.a),
    }
}

/// Bars standing on `ground`, or around it.
fn draw_bars(c: &mut Canvas<'_>, set: &Setup, now: &Now<'_>, at: Rect, around: bool, gap: f32) {
    let n = now.s.bars.len();
    if n == 0 {
        return;
    }
    let step = at.w / n as f32;
    let w = (step * (1.0 - gap)).max(1.5);
    let rest = w.min(5.0);
    let rects: Vec<Rect> = now
        .s
        .bars
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = at.x + i as f32 * step + (step - w) / 2.0;
            let h = (v * at.h).max(rest);
            let y = match around {
                true => at.y + (at.h - h) / 2.0,
                false => at.bottom() - h,
            };
            Rect::new(x, y, w, h)
        })
        .collect();
    let radius = (w / 2.0).min(6.0);
    let a = now.alpha;
    // A soft edge, so that it reads on any wallpaper.
    let edge: Vec<Rect> = rects.iter().map(|r| r.inset(-1.0, -1.0)).collect();
    c.fill_round_rects_paint(&edge, radius + 1.0, &Paint::Flat(set.other(0.16 * a)));
    if set.rainbow() {
        for (i, r) in rects.iter().enumerate() {
            let k = rainbow(i as f32 / n as f32);
            c.fill_round_rects_paint(&[*r], radius, &Paint::Flat(k.with_alpha(a)));
        }
        return;
    }
    let (top, foot) = set.ends();
    let paint = match around {
        true => Paint::across(at, top, foot),
        false => Paint::down(at, top, foot),
    };
    c.fill_round_rects_paint(&rects, radius, &paint.faded(a));
}

fn draw_circle(c: &mut Canvas<'_>, set: &Setup, now: &Now<'_>) {
    let (w, h) = set.size;
    let mid = (w / 2.0, h / 2.0);
    let whole = w.min(h) / 2.0;
    let r0 = whole * (0.56 + 0.025 * now.s.bass);
    let room = whole - r0 - 6.0;
    let n = now.s.bars.len();
    let a = now.alpha;
    let (top, foot) = set.ends();
    let width = (core::f32::consts::TAU * r0 / (2.0 * n.max(1) as f32) * 0.58).max(2.0);
    // Low tones at the bottom, the same on both sides.
    for (i, v) in now.s.bars.iter().enumerate() {
        let t = (i as f32 + 0.5) / n as f32;
        let color = match set.rainbow() {
            true => rainbow(t),
            false => mixed(foot, top, *v),
        };
        let len = (v * room).max(width);
        for side in [-1.0, 1.0] {
            let turn = 0.5 + side * t * 0.5;
            c.turned(mid, turn, |c| {
                let r = Rect::new(mid.0 - width / 2.0, mid.1 - r0 - 4.0 - len, width, len);
                c.fill_round_rect(r, width / 2.0, color.with_alpha(a));
            });
        }
    }
    let r = r0 - 6.0;
    let disc = Rect::new(mid.0 - r, mid.1 - r, 2.0 * r, 2.0 * r);
    match now.cover {
        Some(i) if a > 0.99 => c.fill_round_rect_image_cover(i, disc, r),
        _ => c.fill_round_rect(disc, r, Color::rgba(20, 22, 28, 0.62 * a)),
    }
    c.stroke_ellipse(mid.0, mid.1, r - 0.5, r - 0.5, white(0.16 * a), 1.0);
}

/// A smooth line through the bars' tops.
fn smooth(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let n = points.len();
    let mut v = Vec::with_capacity(n * 6);
    for i in 0..n.saturating_sub(1) {
        let p = |k: isize| points[(i as isize + k).clamp(0, n as isize - 1) as usize];
        let (a, b, c, d) = (p(-1), p(0), p(1), p(2));
        for s in 0..6 {
            let t = s as f32 / 6.0;
            let k = |a: f32, b: f32, c: f32, d: f32| {
                0.5 * (2.0 * b
                    + (c - a) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                    + (3.0 * b - a - 3.0 * c + d) * t * t * t)
            };
            v.push((k(a.0, b.0, c.0, d.0), k(a.1, b.1, c.1, d.1)));
        }
    }
    v.extend(points.last());
    v
}

fn draw_wave(c: &mut Canvas<'_>, set: &Setup, now: &Now<'_>, at: Rect) {
    let n = now.s.bars.len();
    if n < 3 {
        return;
    }
    let (top, foot) = set.ends();
    let a = now.alpha;
    // Three of them, one behind the other, each a little other.
    for (k, strength) in [(2, 0.22), (1, 0.34), (0, 0.6)] {
        let lag = k as f32;
        let points: Vec<(f32, f32)> = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let j = ((i + k * 5) % n).min(n - 1);
                let ends = (t * core::f32::consts::PI).sin().max(0.0).powf(0.6);
                let sway = 0.05 * (t * 9.0 + now.t * (0.7 + 0.2 * lag) + lag * 2.0).sin();
                let v = (now.s.bars[j] * (1.0 - 0.18 * lag) + sway * now.s.bass).max(0.0) * ends;
                (at.x + t * at.w, at.bottom() - 3.0 - v * (at.h - 8.0))
            })
            .collect();
        let line = smooth(&points);
        let mut area = line.clone();
        area.push((at.right(), at.bottom()));
        area.push((at.x, at.bottom()));
        let (p, q) = match set.rainbow() {
            true => (rainbow(0.1 * lag), rainbow(0.35 + 0.1 * lag)),
            false => (top, foot),
        };
        let fill = Paint::down(at, p.with_alpha(strength * a), q.with_alpha(0.03 * a));
        c.fill_polygon_paint(&area, &fill);
        if k == 0 {
            c.polyline(&line, p.with_alpha(0.95 * a), 2.0);
        }
    }
}

fn draw_dots(c: &mut Canvas<'_>, set: &Setup, now: &Now<'_>, at: Rect) {
    let n = now.s.bars.len().max(1);
    let step = at.w / n as f32;
    let rows = ((at.h / step) as usize).max(3);
    let r = step * 0.30;
    let (top, foot) = set.ends();
    let a = now.alpha;
    let mut off = Vec::new();
    for (i, v) in now.s.bars.iter().enumerate() {
        let lit = (v * rows as f32).round() as usize;
        for k in 0..rows {
            let x = at.x + (i as f32 + 0.5) * step - r;
            let y = at.bottom() - (k as f32 + 0.5) * step - r;
            let dot = Rect::new(x, y, 2.0 * r, 2.0 * r);
            if k >= lit.max(1) {
                off.push(dot);
                continue;
            }
            let color = match set.rainbow() {
                true => rainbow(i as f32 / n as f32),
                false => mixed(foot, top, k as f32 / rows as f32),
            };
            c.fill_round_rect(dot, r, color.with_alpha(a));
        }
    }
    let faint = if set.dark {
        black(0.12 * a)
    } else {
        white(0.10 * a)
    };
    c.fill_round_rects_paint(&off, r, &Paint::Flat(faint));
}

fn draw_stage(c: &mut Canvas<'_>, kit: &Kit, set: &Setup, now: &Now<'_>) {
    let (w, h) = set.size;
    let side = (h * 0.34).clamp(48.0, 120.0);
    let bars = Rect::new(0.0, 0.0, w, (h - side - 18.0).max(20.0));
    draw_bars(c, set, now, bars, false, 0.36);
    let a = now.alpha;
    let y = h - side;
    let cover = Rect::new(0.0, y, side, side);
    match now.cover {
        Some(i) if a > 0.99 => c.fill_round_rect_image_cover(i, cover, 4.0),
        _ => {
            c.fill_round_rect(cover, 4.0, Color::rgba(20, 22, 28, 0.6 * a));
            let note = crate::gadget::Type::glyph(side * 0.36);
            kit.text(c, "\u{E8D6}", note, cover, white(0.8 * a));
        }
    }
    let title = face(&set.font, FONT_DISPLAY, side * 0.46, 700);
    let artist = face(&set.font, FONT_DISPLAY, side * 0.24, 400);
    let x = side + 20.0;
    let shown = match set.title.is_empty() {
        true => "Nothing is playing",
        false => &set.title,
    };
    let color = set.main();
    let under = set.other(0.45 * a);
    if let Some(l) = style::fitted(kit, shown, &title, w - x) {
        for (dy, k) in [(1.0, under), (0.0, color.with_alpha(a))] {
            c.line_of_text(&l, x - l.ink.x, y + side * 0.47 + dy, &Paint::Flat(k));
        }
    }
    if let Some(l) = style::fitted(kit, &set.artist, &artist, w - x) {
        for (dy, k) in [(1.0, under), (0.0, color.with_alpha(0.85 * a))] {
            c.line_of_text(&l, x - l.ink.x, y + side * 0.88 + dy, &Paint::Flat(k));
        }
    }
}

fn paint(c: &mut Canvas<'_>, kit: &Kit, set: &Setup, now: &Now<'_>) {
    if now.alpha <= 0.0 {
        return;
    }
    let (w, h) = set.size;
    let all = Rect::new(0.0, 0.0, w, h);
    match set.design {
        Design::Bars => draw_bars(c, set, now, all, false, 0.36),
        Design::Mirror => draw_bars(c, set, now, all, true, 0.45),
        Design::Circle => draw_circle(c, set, now),
        Design::Wave => draw_wave(c, set, now, all),
        Design::Dots => draw_dots(c, set, now, all),
        Design::Stage => draw_stage(c, kit, set, now),
        Design::Edge => draw_bars(c, set, now, all, false, 0.30),
    }
}

/// The two colors that stand for a cover: its most lively one, lighter and darker.
fn colors_of(p: &Pixels) -> Option<(Color, Color)> {
    let mut best = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); 12];
    for px in p.data.as_chunks::<4>().0.iter().step_by(7) {
        let (b, g, r) = (px[0] as f32, px[1] as f32, px[2] as f32);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        if max < 40.0 {
            continue;
        }
        let sat = (max - min) / max;
        let hue = if max - min < 1.0 {
            0.0
        } else if max == r {
            ((g - b) / (max - min)).rem_euclid(6.0)
        } else if max == g {
            (b - r) / (max - min) + 2.0
        } else {
            (r - g) / (max - min) + 4.0
        };
        let k = &mut best[((hue * 2.0) as usize).min(11)];
        let weight = 0.02 + sat * sat * (max / 255.0);
        *k = (
            k.0 + r * weight,
            k.1 + g * weight,
            k.2 + b * weight,
            k.3 + weight,
        );
    }
    let top = best.into_iter().max_by(|a, b| a.3.total_cmp(&b.3))?;
    if top.3 <= 0.0 {
        return None;
    }
    let (r, g, b) = (top.0 / top.3, top.1 / top.3, top.2 / top.3);
    // As bright as it can be.
    let k = 255.0 / r.max(g).max(b).max(1.0);
    let c = Color::rgba((r * k) as u8, (g * k) as u8, (b * k) as u8, 1.0);
    Some((mixed(c, white(1.0), 0.45), c))
}

pub struct Visual {
    setup: Setup,
    /// Only whether it is dark behind it is of use here.
    ink: Ink,
    media: Option<Media>,
    song: Option<NowPlaying>,
    live: Option<Live>,
    /// Draws itself, with made-up music: in the gallery and in pictures.
    sample: Option<Spectrum>,
    cover: Option<Image>,
    drawing: bool,
}

impl Visual {
    pub fn new(_kit: &Kit, opts: &Opts) -> Self {
        Self {
            setup: Setup::read(opts),
            ink: Ink::read(opts, ("white", "accent", style::Shade::None)),
            media: None,
            song: None,
            live: None,
            sample: None,
            cover: None,
            drawing: false,
        }
    }

    /// Tells the thread how it looks.
    fn tell(&self) {
        let Some(l) = &self.live else { return };
        {
            let mut s = l.state.setup();
            let (spot, dark) = (s.spot, s.dark);
            *s = Setup {
                spot,
                dark,
                ..self.setup.clone()
            };
        }
        l.state.changed.store(true, SeqCst);
        l.wake();
    }

    fn song_changed(&mut self, cx: &mut Cx<'_>) {
        let now = self.media.as_ref().and_then(Media::current);
        let cover = now.as_ref().and_then(|n| n.cover.clone());
        let pixels = cover.and_then(|b| cx.kit.r.decode_bytes(&b, 512).ok());
        self.setup.covers = pixels.as_ref().and_then(colors_of);
        if let Some(l) = &self.live
            && let Ok(mut c) = l.state.cover.lock()
        {
            *c = pixels.map(Arc::new);
        }
        (self.setup.title, self.setup.artist) = match &now {
            Some(n) => (n.title.clone(), n.artist.clone()),
            None => Default::default(),
        };
        self.song = now;
        self.tell();
    }

    fn listen(&mut self, cx: &mut Cx<'_>) {
        let wants = self.setup.design.wants_song(&self.setup);
        if wants && self.media.is_none() {
            self.media = Some(Media::start_with_covers(cx.win, SONG));
        } else if !wants {
            self.media = None;
        }
    }

    /// Whether anybody can see it: else the thread sleeps.
    fn look(&mut self, cx: &mut Cx<'_>) {
        let seen = cx.seen();
        if let Some(l) = &self.live {
            let on = seen == Seen::Yes;
            if l.state.seen.swap(on, SeqCst) != on {
                l.state.changed.store(true, SeqCst);
                l.wake();
            }
        }
        cx.set_paused(seen == Seen::Covered);
        match seen {
            Seen::Yes if self.drawing => cx.win.set_timer(T_LOOK, LOOK_MS),
            Seen::Yes | Seen::Off => cx.win.kill_timer(T_LOOK),
            Seen::Covered => cx.win.set_timer(T_LOOK, COVERED_MS),
        }
    }
}

impl Gadget for Visual {
    fn size(&self) -> (f32, f32) {
        self.setup.size
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, _look: Look) {
        if let Some(l) = &self.live {
            // The picture's window draws it, where this one is.
            let mut s = l.state.setup();
            s.spot = Spot {
                origin: c.origin(),
                dpi: c.dpi(),
            };
            s.dark = self.ink.dark && self.ink.plain;
            return;
        }
        let Some(s) = &self.sample else { return };
        let now = Now {
            s,
            t: 3.0,
            cover: self.cover.as_ref(),
            alpha: 1.0,
        };
        let setup = Setup {
            dark: self.ink.dark && self.ink.plain,
            ..self.setup.clone()
        };
        paint(c, kit, &setup, &now);
    }

    fn solid(&self) -> bool {
        true
    }

    fn ink(&mut self) -> Option<&mut Ink> {
        Some(&mut self.ink)
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        if self.setup.design == Design::Edge && cx.opts.get("w").is_none() {
            // As wide as the display.
            let b = cx.body;
            let m = monitor::containing((b.left + b.right) / 2, (b.top + b.bottom) / 2);
            if let Some(m) = m {
                let w = (m.work.width() as f32 / cx.scale).floor();
                cx.opts.set("w", w.to_string());
                cx.save = true;
                self.setup.size.0 = w;
            }
        }
        let state = Arc::new(State {
            seen: AtomicBool::new(true),
            changed: AtomicBool::new(true),
            setup: Mutex::new(self.setup.clone()),
            cover: Mutex::new(None),
        });
        self.live = Live::start(cx.win, state)
            .inspect_err(|e| eprintln!("visualizer: {e}"))
            .ok();
        self.listen(cx);
    }

    fn told(&mut self, cx: &mut Cx<'_>, msg: u32) {
        match msg {
            BEGAN | STOPPED => {
                self.drawing = msg == BEGAN;
                self.look(cx);
            }
            SONG => self.song_changed(cx),
            _ => {}
        }
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.look(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.look(cx);
    }

    fn grab(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>, _x: f32, _y: f32) -> Grab {
        Grab::Move
    }

    fn resize(&mut self, cx: &mut Cx<'_>, w: f32, h: f32) {
        self.setup.size = (w.round().max(120.0), h.round().max(48.0));
        cx.opts.set("w", self.setup.size.0.to_string());
        cx.opts.set("h", self.setup.size.1.to_string());
        self.tell();
        cx.redraw = true;
    }

    fn free_size(&self) -> Option<((f32, f32), (f32, f32))> {
        Some(((120.0, 48.0), (8000.0, 1200.0)))
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        let old = self.setup.clone();
        let mut s = Setup::read(cx.opts);
        if s.design != old.design {
            for k in ["w", "h"] {
                cx.opts.remove(k);
            }
            s = Setup::read(cx.opts);
            cx.save = true;
        }
        self.setup = Setup {
            covers: old.covers,
            title: old.title,
            artist: old.artist,
            ..s
        };
        self.ink = Ink::read(cx.opts, ("white", "accent", style::Shade::None));
        self.listen(cx);
        self.tell();
        cx.redraw = true;
    }

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        let u = self.setup.design.usual();
        let slider = |key, label, range, usual, unit| Control::Slider {
            key,
            label,
            range,
            usual,
            unit,
        };
        let mut v = vec![
            Control::Head("Colors"),
            Control::choice(
                "colors",
                "From",
                &[("", "Own"), ("cover", "The cover"), ("rainbow", "Rainbow")],
            ),
            Control::Color {
                key: "color",
                label: "Color",
                default: "white",
                none: None,
            },
            Control::Color {
                key: "fade",
                label: "Fades into",
                default: "",
                none: Some("Nothing"),
            },
        ];
        if self.setup.design == Design::Stage {
            v.push(Control::Font {
                key: "font",
                label: "Font",
            });
        }
        v.extend([
            Control::Head("How it moves"),
            slider("count", "How many", (8.0, 160.0, 1.0), u.1, ""),
            slider("gain", "Sensitivity", (25.0, 300.0, 5.0), 100.0, " %"),
            slider("smooth", "Smoothness", (0.0, 100.0, 5.0), u.2, " %"),
            slider("weight_of", "Falls", (25.0, 300.0, 5.0), 100.0, " %"),
            slider("low", "Lowest tone", (20.0, 500.0, 10.0), 40.0, " Hz"),
            slider(
                "high",
                "Highest tone",
                (3000.0, 20_000.0, 500.0),
                14_000.0,
                " Hz",
            ),
            Control::choice(
                "fps",
                "Frames a second",
                &[("30", "30"), ("", "60"), ("display", "As the display")],
            ),
            Control::switch("hide", "Gone when nothing plays", true),
        ]);
        v
    }

    fn show_sample(&mut self, kit: &Kit) {
        let mut s = Spectrum::default();
        for i in 0..30 {
            s.hear(&made_up(
                20.0 + i as f32 / 60.0,
                loopback::RATE as usize / 60,
            ));
            s.look(&self.setup.manner, loopback::RATE, 1.0 / 60.0);
        }
        self.sample = Some(s);
        self.setup.title = "Murder of Crows".into();
        self.setup.artist = "The Night Flights".into();
        self.cover = crate::song::sample_cover(kit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_have_a_color() {
        // Mostly grey, some orange.
        let mut data = Vec::new();
        for i in 0..4096u32 {
            data.extend(match i % 5 {
                0 => [20, 120, 240, 255],
                _ => [90, 92, 94, 255],
            });
        }
        let p = Pixels {
            width: 64,
            height: 64,
            data,
        };
        let (_, c) = colors_of(&p).unwrap();
        assert!(c.r > c.g && c.g > c.b, "{c:?}");
        let dark = Pixels {
            width: 2,
            height: 2,
            data: vec![0; 16],
        };
        assert!(colors_of(&dark).is_none());
    }

    #[test]
    fn lines_are_smooth() {
        let v = smooth(&[(0.0, 0.0), (1.0, 1.0), (2.0, 0.0)]);
        assert_eq!(v.len(), 13);
        assert_eq!(v[0], (0.0, 0.0));
        assert_eq!(v[6], (1.0, 1.0));
        assert_eq!(v[12], (2.0, 0.0));
    }

    #[test]
    fn settings_have_bounds() {
        let mut o = Opts::default();
        o.set("design", "edge");
        o.set("count", "100000");
        o.set("w", "-5");
        let s = Setup::read(&o);
        assert_eq!(
            (s.design, s.manner.count, s.size.0),
            (Design::Edge, 200, 120.0)
        );
    }
}
