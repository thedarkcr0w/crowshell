//! `crowshell --measure [seconds [rounds]]`: what the dock costs, without getting in anyone's way.
//!
//! Runs the real dock (its windows, panels, WinEvent hooks, workers and drawing) beside the one
//! the user has running, with every window kept hidden and everything that acts on the rest of
//! the system left out: the appbar, the tray host, the stock taskbar, the Windows key and
//! hotkeys, the clipboard listener, Night light, the desktop and Explorer. Prints a JSON line
//! when started and after `seconds` of idling, then opens and closes every panel (hidden too,
//! so nothing takes the focus), as many times as `rounds` (2), and prints after each round and
//! after idling again.
//! The numbers go into `docs/measurements/`.

use std::time::Instant;

use crow_win32::Win;
use crow_win32::procs;

use crate::App;

/// The measured dock's timer: first the idle time, then the steps below.
pub const TIMER: usize = 90;
/// The window class, so nothing takes it for the user's dock.
pub const CLASS: &str = "CrowShell.Dock.Measure";
/// How long starting up may take (the installed apps and icons are read) before it counts as
/// idling.
const START_MS: u32 = 6_000;
/// Time each panel stays open, and closed, in the second part.
const STEP_MS: u32 = 900;

pub struct Run {
    idle_ms: u32,
    /// How often each panel is opened and closed.
    rounds: usize,
    step: usize,
    launched: Instant,
    first_frame: bool,
    /// The background apps panel is open.
    tray_open: bool,
    /// What the figures since the last mark are against.
    since: Instant,
    cpu_at: u64,
    frames_at: u64,
}

impl Run {
    pub fn new(seconds: u32, rounds: usize) -> Self {
        Self {
            rounds,
            idle_ms: seconds * 1000,
            step: 0,
            launched: Instant::now(),
            first_frame: false,
            tray_open: false,
            since: Instant::now(),
            cpu_at: 0,
            frames_at: 0,
        }
    }

    pub fn begin(&mut self, win: Win) {
        win.set_timer(TIMER, START_MS);
    }

    /// The dock drew a frame: the first one is reported.
    pub fn frame(&mut self) {
        if !self.first_frame {
            self.first_frame = true;
            let ms = self.launched.elapsed().as_millis();
            println!("{{\"at\":\"first frame\",\"ms\":{ms}}}");
        }
    }
}

fn mb(v: u64) -> f64 {
    (v as f64 / 1048576.0 * 10.0).round() / 10.0
}

/// Opens or closes one panel.
type Toggle = fn(&mut App, Win);

const PANELS: [(&str, Toggle); 9] = [
    ("launcher", App::toggle_start),
    ("run", App::toggle_run),
    ("quick settings", App::toggle_quick),
    ("calendar", App::toggle_calendar),
    ("system monitor", App::toggle_monitor),
    ("clipboard", App::toggle_clipboard),
    ("emoji", App::toggle_emoji),
    ("task view", App::toggle_taskview),
    ("background apps", toggle_tray),
];

fn toggle_tray(app: &mut App, win: Win) {
    let open = app.measure.as_ref().is_some_and(|m| m.tray_open);
    match (&app.tray_panel, open) {
        (Some((w, _, _)), true) => w.win().post(crate::tray_panel::HIDE, 0, 0),
        _ => app.open_tray_panel(win),
    }
    if let Some(m) = &mut app.measure {
        m.tray_open = !open;
    }
}

/// The next step, on [`TIMER`].
pub fn step(app: &mut App, win: Win) {
    let Some(m) = &mut app.measure else { return };
    let step = m.step;
    m.step += 1;
    let (idle, rounds) = (m.idle_ms, m.rounds);
    let next = match step {
        0 => {
            report(app, "started");
            mark(app);
            idle
        }
        1 => {
            report(app, "idle");
            mark(app);
            STEP_MS
        }
        // Each panel opens, then closes; more than once, to notice what is never given back.
        s if s - 2 < PANELS.len() * 2 * rounds => {
            if s > 2 && (s - 2) % (PANELS.len() * 2) == 0 {
                report(app, &format!("round {}", (s - 2) / (PANELS.len() * 2)));
            } else if crate::debug() {
                report(app, &format!("before panel step {}", s - 2));
            }
            let (name, toggle) = PANELS[(s - 2) / 2 % PANELS.len()];
            let opens = (s - 2) % 2 == 0;
            let what = if opens { "opens" } else { "closes" };
            crow_win32::trace::mark(&format!("{name} {what}"));
            toggle(app, win);
            STEP_MS
        }
        s if s - 2 == PANELS.len() * 2 * rounds => {
            report(app, "panels");
            mark(app);
            idle
        }
        _ => {
            report(app, "idle after panels");
            win.close();
            return;
        }
    };
    win.set_timer(TIMER, next);
}

fn frames(app: &App) -> u64 {
    app.surface.as_ref().map_or(0, |s| s.frames())
}

/// Starts counting afresh.
fn mark(app: &mut App) {
    let cpu = procs::stats(std::process::id()).map_or(0, |s| s.cpu_time);
    let frames = frames(app);
    if let Some(m) = &mut app.measure {
        m.since = Instant::now();
        m.cpu_at = cpu;
        m.frames_at = frames;
    }
}

fn report(app: &App, what: &str) {
    crow_win32::trace::mark(what);
    let pid = std::process::id();
    let (Some(m), Some(s)) = (&app.measure, procs::stats(pid)) else {
        return;
    };
    let secs = m.since.elapsed().as_secs_f64().max(0.001);
    let cpu = (s.cpu_time - m.cpu_at) as f64 / 10_000.0 / secs * 60.0;
    let frames = frames(app) - m.frames_at;
    let handles = procs::Proc::open(pid).and_then(|p| p.handle_count());
    let threads = procs::snapshot()
        .unwrap_or_default()
        .iter()
        .find(|e| e.pid == pid)
        .map_or(0, |e| e.threads);
    println!(
        "{{\"at\":\"{what}\",\"private_mb\":{},\"working_set_mb\":{},\"threads\":{threads},\
         \"handles\":{},\"cpu_ms_per_min\":{cpu:.0},\"frames\":{frames},\"seconds\":{secs:.0}}}",
        mb(s.private),
        mb(s.working_set),
        handles.unwrap_or(0),
    );
}
