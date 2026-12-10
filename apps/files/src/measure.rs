//! Measuring the desktop (`docs/measurements/`): with `CROWSHELL_MEASURE_DESKTOP=<count>[,<s>]`,
//! `--desktop` makes a second desktop beside the one that runs, to the right of every display,
//! where nothing of it is seen: the icons and the wallpapers of two displays (a second one is
//! made up where there is none), under other window class names, and nothing to wallpaper
//! apps. After a few seconds it prints its memory, moves the pointer's highlight over `count`
//! icons, prints what that cost, and closes after two (or `s`) seconds.
//!
//! Windows doesn't ask windows off the screen to paint, so this does ([`PAINT`]).

use std::time::Duration;

use crow_win32::monitor::{self, MonitorRects};
use crow_win32::procs::Proc;
use crow_win32::{PxRect, Win, msg};

pub const CLASS: &str = "CrowShell.Desktop.Measured";
pub const WALL_CLASS: &str = "CrowShell.Wallpaper.Measured";

pub const TIMER: usize = 2;
pub const SETTLE_MS: u32 = 6000;
const LIMIT_MS: u32 = 30_000;
/// Posted after each redraw.
pub const STEP: u32 = msg::WM_APP + 20;
/// Posted to the windows to draw.
pub const PAINT: u32 = msg::WM_APP + 21;

pub struct Measure {
    /// Where the displays end: everything is to the right of it.
    pub left: i32,
    count: usize,
    /// How long it stays at the end, for a look from outside.
    look_ms: u32,
    running: bool,
    done: usize,
    /// CPU time of the process (100 ns) when the redraws began.
    cpu: u64,
    drawing: Duration,
    over: bool,
}

/// The displays, and another one like the first where there is only one.
pub fn displays() -> Vec<(MonitorRects, bool)> {
    let mut all = monitor::all();
    if let [(m, _)] = all[..] {
        let w = m.monitor.width();
        let beside = |r: PxRect| PxRect {
            left: r.left + w,
            right: r.right + w,
            ..r
        };
        let other = MonitorRects {
            monitor: beside(m.monitor),
            work: beside(m.work),
        };
        all.push((other, false));
    }
    all
}

pub fn left() -> i32 {
    let all = monitor::all();
    all.iter().map(|(m, _)| m.monitor.right).max().unwrap_or(0)
}

impl Measure {
    /// What `CROWSHELL_MEASURE_DESKTOP` asks for.
    pub fn wanted() -> Option<Self> {
        let asked = std::env::var("CROWSHELL_MEASURE_DESKTOP").ok()?;
        let mut asked = asked.split(',').map(|n| n.parse().unwrap_or(0u32));
        let count = asked.next().unwrap_or(0) as usize;
        Some(Self {
            left: left(),
            count,
            look_ms: asked.next().unwrap_or(2).saturating_mul(1000),
            running: false,
            done: 0,
            cpu: 0,
            drawing: Duration::ZERO,
            over: false,
        })
    }

    /// A frame was drawn and shown in `took`.
    pub fn drawn(&mut self, win: Win, took: Duration) {
        if self.running {
            self.done += 1;
            self.drawing += took;
            win.post(STEP, 0, 0);
        }
    }

    /// The next thing to do, after a redraw or because of the `timer`: the icon to highlight,
    /// of `icons`.
    pub fn step(&mut self, win: Win, icons: usize, timer: bool) -> Option<usize> {
        if self.over {
            if timer {
                msg::post_quit(0);
            }
            return None;
        }
        let late = self.running && timer;
        if !self.running {
            // It ends by itself, whatever happens.
            win.set_timer(TIMER, LIMIT_MS);
            report("loaded");
            self.running = true;
            self.cpu = cpu();
        }
        if self.done < self.count && icons > 1 && !late {
            return Some((self.done + 1) % icons);
        }
        if self.done > 0 {
            let n = self.done as f64;
            let ms = (cpu() - self.cpu) as f64 / 10_000.0;
            let drawing = self.drawing.as_secs_f64() * 1000.0;
            println!(
                "{} highlights over {icons} icons: {:.2} ms CPU, {:.2} ms each",
                self.done,
                ms / n,
                drawing / n
            );
        }
        report("after");
        self.running = false;
        self.over = true;
        win.set_timer(TIMER, self.look_ms);
        None
    }
}

fn cpu() -> u64 {
    let me = Proc::open(std::process::id());
    me.and_then(|p| p.times()).map_or(0, |(_, t)| t)
}

fn report(when: &str) {
    let Some((private, working, peak)) = Proc::open(std::process::id()).and_then(|p| p.memory())
    else {
        return;
    };
    let mb = |b: u64| b as f64 / 1048576.0;
    println!(
        "{when}: {:.1} MB private, {:.1} MB working set ({:.1} at most)",
        mb(private),
        mb(working),
        mb(peak)
    );
}
