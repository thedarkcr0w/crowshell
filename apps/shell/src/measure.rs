//! `crowshell --measure [seconds [rounds [events]]]`: what the dock costs, without getting in
//! anyone's way.
//!
//! Runs the real dock (its windows, panels, WinEvent hooks, workers and drawing) beside the one
//! the user has running, with every window kept hidden and everything that acts on the rest of
//! the system left out: the appbar, the tray host, the stock taskbar, the Windows key and
//! hotkeys, the clipboard listener, Night light, the desktop and Explorer. Prints a JSON line
//! when started and after `seconds` of idling, then opens and closes every panel (hidden too,
//! so nothing takes the focus), as many times as `rounds` (2), and prints after each round and
//! after idling again, and how long each panel took to open. Then come `events` (0) of what
//! happens in a day, as fast as they can: panels, windows, icons, copies, notifications,
//! songs; what is never given back adds up.
//!
//! `scripts/check-memory.ps1` compares the numbers with what they may be.
//!
//! `timers` counts how often a timer woke the dock. `CROWSHELL_MEASURE_FULLSCREEN=1`: from the
//! first report on, the dock acts as if an app (a game) filled its display, to see what it
//! still does then.

use std::time::Instant;

use crow_win32::clipboard::Clip;
use crow_win32::{Win, memory, procs};

use crow_win32::media::NowPlaying;

use crate::App;
use crate::layout::Hit;

/// The measured dock's timer: first the idle time, then the steps below.
pub const TIMER: usize = 90;
/// The window class, so nothing takes it for the user's dock.
pub const CLASS: &str = "CrowShell.Dock.Measure";
/// How long starting up may take (the installed apps and icons are read) before it counts as
/// idling.
const START_MS: u32 = 6_000;
/// Time each panel stays open, and closed, in the second part.
const STEP_MS: u32 = 900;
/// Between two events of the third.
const EVENT_MS: u32 = 10;

pub struct Run {
    idle_ms: u32,
    /// How often each panel is opened and closed.
    rounds: usize,
    events: usize,
    /// So many of them happened.
    happened: usize,
    step: usize,
    /// When a panel was asked to open, and what it took each to be drawn, in milliseconds.
    asked: Instant,
    opened: Vec<(&'static str, f64)>,
    launched: Instant,
    first_frame: bool,
    /// The background apps panel is open.
    tray_open: bool,
    /// What the figures since the last mark are against.
    since: Instant,
    cpu_at: u64,
    cycles_at: u64,
    frames_at: u64,
    /// Times a timer of the dock went off, and how many of them at the last mark.
    pub woke: u64,
    woke_at: u64,
    /// `CROWSHELL_MEASURE_FULLSCREEN`: an app is to fill the display.
    pub full: bool,
}

impl Run {
    pub fn new(seconds: u32, rounds: usize, events: usize) -> Self {
        Self {
            rounds,
            events,
            happened: 0,
            asked: Instant::now(),
            opened: Vec::new(),
            idle_ms: seconds * 1000,
            step: 0,
            launched: Instant::now(),
            first_frame: false,
            tray_open: false,
            since: Instant::now(),
            cpu_at: 0,
            cycles_at: 0,
            frames_at: 0,
            woke: 0,
            woke_at: 0,
            full: std::env::var_os("CROWSHELL_MEASURE_FULLSCREEN").is_some(),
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
    let panels = PANELS.len() * 2 * rounds;
    let next = match step {
        0 => {
            report(app, "started");
            mark(app);
            if app.measure.as_ref().is_some_and(|m| m.full) {
                fill(app, win);
            }
            idle
        }
        1 => {
            report(app, "idle");
            mark(app);
            STEP_MS
        }
        // All of them happened.
        _ if app.measure.as_ref().is_some_and(|m| m.happened > 0) => {
            if !event(app, win) {
                win.set_timer(TIMER, EVENT_MS);
                return;
            }
            report(app, "events");
            mark(app);
            if let Some(m) = &mut app.measure {
                (m.events, m.happened) = (0, 0);
                m.step = 2 + panels + 2;
            }
            idle
        }
        // Each panel opens, then closes; more than once, to notice what is never given back.
        s if s - 2 < panels => {
            if s > 2 && (s - 2) % (PANELS.len() * 2) == 0 {
                report(app, &format!("round {}", (s - 2) / (PANELS.len() * 2)));
            } else if crate::debug() {
                report(app, &format!("before panel step {}", s - 2));
            }
            let (name, toggle) = PANELS[(s - 2) / 2 % PANELS.len()];
            let opens = (s - 2) % 2 == 0;
            let what = if opens { "opens" } else { "closes" };
            crow_win32::trace::mark(&format!("{name} {what}"));
            if let Some(m) = &mut app.measure {
                match opens {
                    true => m.asked = Instant::now(),
                    false => {
                        let at = crow_render::first_drawn();
                        let took = at.and_then(|t| t.checked_duration_since(m.asked));
                        let ms = took.map(|t| t.as_secs_f64() * 1000.0);
                        m.opened.extend(ms.map(|ms| (name, ms)));
                    }
                }
            }
            toggle(app, win);
            STEP_MS
        }
        s if s - 2 == panels => {
            report(app, "panels");
            report_opened(app);
            mark(app);
            idle
        }
        s if s - 2 == panels + 1 => {
            report(app, "idle after panels");
            mark(app);
            if app.measure.as_ref().is_none_or(|m| m.events == 0) {
                win.close();
                return;
            }
            event(app, win);
            EVENT_MS
        }
        _ => {
            report(app, "idle after events");
            win.close();
            return;
        }
    };
    win.set_timer(TIMER, next);
}

/// The next thing that happens in a day; whether that was all.
fn event(app: &mut App, win: Win) -> bool {
    let Some(m) = &mut app.measure else {
        return true;
    };
    if m.happened >= m.events {
        return true;
    }
    let n = m.happened;
    m.happened += 1;
    if n > 0 && n.is_multiple_of(1000) {
        report(app, &format!("{n} events"));
    }
    match n % 10 {
        // A panel opens, and closes.
        0 | 5 => PANELS[n / 10 % PANELS.len()].1(app, win),
        // Windows come, go and change their names.
        1 | 6 => {
            app.dock.list.resync();
            app.refresh_apps(win);
            app.place(win);
        }
        // Another song, and silence again.
        2 => {
            app.dock.media = (n / 10).is_multiple_of(2).then(|| NowPlaying {
                title: format!("Song {n}"),
                artist: "Somebody".into(),
                playing: true,
                ..Default::default()
            });
            app.place(win);
        }
        3 => {
            let text = format!("Copy {n}: {}", "something to keep ".repeat(n % 40));
            app.clip.borrow_mut().add(Clip::Text(text));
            if n.is_multiple_of(500) {
                app.clip.borrow_mut().add(picture(n));
            }
        }
        4 => {
            crate::calendar_panel::keep(crate::calendar_panel::Kept {
                app: format!("App {}", n % 7),
                image: None,
                title: format!("Message {n}"),
                text: "Something happened.".into(),
                program: None,
            });
            if let Some((w, _, _)) = &app.calendar {
                w.win().post(crate::calendar_panel::KEPT_ONE, 0, 0);
            }
        }
        7 => {
            let level = (n % 100) as f32 / 100.0;
            app.dock.volume = Some((level, false));
            app.show_osd(win, crate::osd::Content::Volume(app.dock.volume));
            app.request_frame(win);
        }
        8 => {
            app.dock.hover = match n / 10 % 4 {
                0 => Some(Hit::Start),
                1 => Some(Hit::Clock),
                2 => Some(Hit::Tray),
                _ => None,
            };
            app.update_tooltip(win);
            app.request_frame(win);
        }
        // The icons are read again, at another size.
        _ if n % 200 == 9 => {
            let d = if n % 400 == 9 { 144 } else { 96 };
            app.dock.refresh_apps(d, None);
            app.refresh_apps(win);
        }
        _ => app.sample_pc(win),
    }
    false
}

/// A screenshot, each with something else on it.
fn picture(n: usize) -> Clip {
    let (w, h) = (1280i32, 720i32);
    let mut dib = Vec::with_capacity(40 + (w * h * 4) as usize);
    for v in [40, w, h, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        dib.extend_from_slice(&v.to_le_bytes());
    }
    let mut x = n as u32 | 1;
    for i in 0..(w * h) as u32 {
        if i % 64 == 0 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        }
        dib.extend_from_slice(&(x >> 8).to_le_bytes());
    }
    Clip::Dib(dib)
}

/// The median of how long each panel took to open.
fn report_opened(app: &App) {
    let Some(m) = &app.measure else { return };
    for (name, _) in PANELS {
        let mut all: Vec<f64> = m
            .opened
            .iter()
            .filter(|o| o.0 == name)
            .map(|o| o.1)
            .collect();
        all.sort_by(f64::total_cmp);
        if let (Some(median), Some(most)) = (all.get(all.len() / 2), all.last()) {
            println!("{{\"opens\":\"{name}\",\"ms\":{median:.1},\"most\":{most:.1}}}");
        }
    }
}

fn frames(app: &App) -> u64 {
    app.surface.as_ref().map_or(0, |s| s.frames())
}

/// As if a game filled the dock's display: the dock is hidden as for one.
fn fill(app: &mut App, win: Win) {
    if let Some(mon) = app.mon {
        app.fullscreen = vec![(win.hwnd(), mon.monitor)];
        app.apply_fullscreen(win);
    }
}

/// Starts counting afresh.
fn mark(app: &mut App) {
    let cpu = procs::stats(std::process::id()).map_or(0, |s| s.cpu_time);
    let frames = frames(app);
    let cycles = memory::cycles();
    if let Some(m) = &mut app.measure {
        m.since = Instant::now();
        m.cpu_at = cpu;
        m.cycles_at = cycles;
        m.frames_at = frames;
        m.woke_at = m.woke;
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
    let timers = m.woke - m.woke_at;
    let handles = procs::Proc::open(pid).and_then(|p| p.handle_count());
    let threads = procs::snapshot()
        .unwrap_or_default()
        .iter()
        .find(|e| e.pid == pid)
        .map_or(0, |e| e.threads);
    // Process times are counted in 16 ms: of little, cycles say more.
    let cycles = (memory::cycles() - m.cycles_at) as f64 / 1e6 / secs * 60.0;
    let (heaps, map) = (memory::heaps(), memory::map());
    let (gdi, user) = memory::objects();
    println!(
        "{{\"at\":\"{what}\",\"private_mb\":{},\"working_set_mb\":{},\"threads\":{threads},\
         \"handles\":{},\"cpu_ms_per_min\":{cpu:.0},\"mcycles_per_min\":{cycles:.0},\
         \"frames\":{frames},\"timers\":{timers},\"seconds\":{secs:.0},\"heaps_mb\":{},\"heaps_used_mb\":{},\
         \"pages_mb\":{},\"library_data_mb\":{},\"libraries\":{},\"stacks\":{},\
         \"stacks_mb\":{},\"gdi\":{gdi},\"user\":{user}}}",
        mb(s.private),
        mb(s.working_set),
        handles.unwrap_or(0),
        mb(heaps.committed),
        mb(heaps.used),
        mb(map.private),
        mb(map.image_data),
        map.images,
        map.stacks,
        mb(map.stack),
    );
}
