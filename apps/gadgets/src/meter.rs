//! The dials of Windows 7's CPU meter: the processor's load and how full the memory is, and
//! the graphics card's load where its driver tells (NVIDIA). Read every two seconds, only
//! while they can be seen.

use crow_render::{Canvas, Color, Rect};
use crow_theme::{AMBER, GREEN, RED};
use crow_ui::menu::Entry;
use crow_win32::nvidia::Nvml;
use crow_win32::procs;

use crate::gadget::{Cx, FIRST_ID, Gadget, Kit, Look, Seen, Type, black, choice, white};
use crate::store::Opts;

const T_READ: usize = 1;
const READ_MS: u32 = 2000;
/// How often it looks whether it can be seen again, while it cannot.
const COVERED_MS: u32 = 10_000;
const M_GPU: usize = FIRST_ID;

/// A reading, in percent.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Reading {
    cpu: u32,
    memory: u32,
    gpu: Option<u32>,
}

#[derive(Default)]
pub struct Meter {
    now: Reading,
    /// Idle and busy processor time at the last reading.
    times: Option<(u64, u64)>,
    nvml: Option<Nvml>,
    wants_gpu: bool,
}

/// Busy time between two readings, in percent.
fn load(before: (u64, u64), now: (u64, u64)) -> u32 {
    let idle = now.0.saturating_sub(before.0);
    let busy = now.1.saturating_sub(before.1);
    match idle + busy {
        0 => 0,
        all => (busy * 100 + all / 2).checked_div(all).unwrap_or(0) as u32,
    }
}

impl Meter {
    pub fn new(opts: &Opts) -> Self {
        Self {
            wants_gpu: opts.is_on("gpu", true),
            ..Default::default()
        }
    }

    fn read(&mut self) -> Reading {
        let times = procs::system_times();
        let cpu = match (self.times, times) {
            (Some(a), Some(b)) => load(a, b),
            _ => 0,
        };
        self.times = times;
        let memory = procs::memory().map_or(0, |m| {
            let used = m.total.saturating_sub(m.available);
            (used * 100).checked_div(m.total).unwrap_or(0) as u32
        });
        Reading {
            cpu,
            memory,
            gpu: self.nvml.as_ref().and_then(|n| n.sample().load_pct),
        }
    }

    fn set_gpu(&mut self) {
        if !self.wants_gpu {
            self.nvml = None;
        } else if self.nvml.is_none() {
            self.nvml = Nvml::open();
        }
    }

    fn tick(&mut self, cx: &mut Cx<'_>) {
        let seen = cx.seen();
        cx.set_paused(seen != Seen::Yes);
        match seen {
            Seen::Yes => {
                cx.win.set_timer(T_READ, READ_MS);
                let now = self.read();
                cx.redraw = now != self.now;
                self.now = now;
            }
            Seen::Covered => {
                cx.win.set_timer(T_READ, COVERED_MS);
                self.times = None;
            }
            Seen::Off => cx.win.kill_timer(T_READ),
        }
    }
}

/// An arc, from and to in parts of the dial's range.
fn arc(c: &mut Canvas<'_>, (cx, cy, r): (f32, f32, f32), from: f32, to: f32, color: Color, w: f32) {
    let points: Vec<(f32, f32)> = (0..=24)
        .map(|i| {
            let (s, k) = angle(from + (to - from) * i as f32 / 24.0).sin_cos();
            (cx + s * r, cy - k * r)
        })
        .collect();
    c.polyline(&points, color, w);
}

/// Where a part of the range is on the dial: three quarters of a turn, open at the bottom.
fn angle(part: f32) -> f32 {
    (part * 270.0 - 135.0).to_radians()
}

fn dial(c: &mut Canvas<'_>, kit: &Kit, (cx, cy, r): (f32, f32, f32), name: &str, percent: u32) {
    let whole = Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r);
    c.shadow(whole, r, 3.0, 12.0, black(0.45));
    let rgb = |r, g, b, a| Color::rgba(r, g, b, a);
    // The rim, and in it the dial: glass, when that is on.
    c.panel(whole, r, rgb(30, 33, 40, 1.0));
    let rim = r * 0.045 + 1.5;
    if c.glass().is_none() {
        c.fill_round_rect_vgradient(whole, r, rgb(150, 160, 174, 1.0), rgb(44, 48, 56, 1.0));
        c.fill_round_rect_vgradient(
            whole.inset(rim, rim),
            r - rim,
            rgb(38, 42, 50, 1.0),
            rgb(10, 11, 14, 1.0),
        );
    } else {
        c.fill_ellipse(cx, cy, r - rim, r - rim, rgb(8, 10, 14, 0.45));
    }
    let at = (cx, cy, r * 0.80);
    let part = percent.min(100) as f32 / 100.0;
    let w = r * 0.085;
    arc(c, at, 0.0, 1.0, white(0.13), w);
    let color = match percent {
        0..60 => GREEN,
        60..85 => AMBER,
        _ => RED,
    };
    if part > 0.0 {
        arc(c, at, 0.0, part, color, w);
    }
    for i in 0..=10 {
        let (s, k) = angle(i as f32 / 10.0).sin_cos();
        let (a, b) = (r * 0.70, r * if i % 5 == 0 { 0.60 } else { 0.65 });
        c.line(
            (cx + s * a, cy - k * a),
            (cx + s * b, cy - k * b),
            white(0.7),
            1.2,
        );
    }
    let box_ = |dy: f32, h: f32| Rect::new(cx - r, cy + r * dy, 2.0 * r, r * h);
    let t = Type::text(r * 0.21).center();
    kit.text(c, name, t, box_(-0.50, 0.28), white(0.6));
    let t = Type::display(r * 0.33).semibold().center();
    kit.text(c, &format!("{percent}%"), t, box_(0.36, 0.44), white(0.95));
    // The needle.
    let (s, k) = angle(part).sin_cos();
    let tip = |along: f32, side: f32| (cx + s * along + k * side, cy - k * along + s * side);
    let half = r * 0.045;
    let needle = [
        tip(-r * 0.16, -half),
        tip(r * 0.66, -half * 0.25),
        tip(r * 0.66, half * 0.25),
        tip(-r * 0.16, half),
    ];
    let shade: Vec<_> = needle.iter().map(|(x, y)| (x + 1.0, y + 2.0)).collect();
    c.fill_polygon(&shade, black(0.4));
    c.fill_polygon(&needle, rgb(255, 122, 50, 1.0));
    c.fill_ellipse(cx, cy, r * 0.105, r * 0.105, rgb(226, 230, 236, 1.0));
    c.fill_ellipse(cx, cy, r * 0.055, r * 0.055, rgb(70, 76, 86, 1.0));
    // Light on the glass over it.
    c.fill_ellipse(cx, cy - r * 0.42, r * 0.70, r * 0.42, white(0.06));
}

impl Gadget for Meter {
    fn size(&self) -> (f32, f32) {
        (212.0, 158.0)
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, _look: Look) {
        let n = self.now;
        match n.gpu {
            Some(gpu) => {
                dial(c, kit, (169.0, 40.0, 39.0), "RAM", n.memory);
                dial(c, kit, (170.0, 118.0, 38.0), "GPU", gpu);
            }
            None => dial(c, kit, (163.0, 50.0, 48.0), "RAM", n.memory),
        }
        dial(c, kit, (70.0, 86.0, 69.0), "CPU", n.cpu);
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.set_gpu();
        self.tick(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.tick(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        if cx.is_paused() {
            self.tick(cx);
        }
    }

    fn double_click(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>) {
        // As Windows 7's: what keeps the PC busy.
        let tasks = std::env::current_exe()
            .ok()
            .and_then(|e| Some(e.parent()?.join("crowshell-tasks.exe")))
            .filter(|e| e.is_file());
        if let Some(t) = tasks
            && let Err(e) = crow_win32::shell::run(&t.to_string_lossy(), "")
        {
            eprintln!("Tasks not opened: {e}");
        }
    }

    fn settings(&self, _opts: &Opts) -> Vec<Entry> {
        vec![choice(M_GPU, "Graphics card", self.wants_gpu)]
    }

    fn pick(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.wants_gpu = !self.wants_gpu;
        cx.opts.set_on("gpu", self.wants_gpu);
        cx.save = true;
        self.set_gpu();
        self.tick(cx);
    }

    fn show_sample(&mut self, _kit: &Kit) {
        self.now = Reading {
            cpu: 23,
            memory: 64,
            gpu: Some(88),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::load;

    #[test]
    fn loads() {
        assert_eq!(load((0, 0), (75, 25)), 25);
        assert_eq!(load((10, 10), (10, 10)), 0);
        assert_eq!(load((10, 10), (10, 30)), 100);
    }
}
