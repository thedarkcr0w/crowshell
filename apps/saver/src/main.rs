//! CrowShell's screen savers: Aurora, Bubbles, Ribbons, Pipes, Starfield, 3D Text (or the
//! time), Mystify, Photos and Blank, drawn by the graphics card. Which one, and how it looks,
//! is in `saver.ini` (Settings > Screen saver).
//!
//! ```text
//! crowshell-saver /s                   # what Windows runs: on every display, until a key or
//!                                      # the mouse (--style aurora: another one than chosen)
//! crowshell-saver /p <window>          # small, in a window of another program's
//! crowshell-saver /c                   # opens Settings on the page of the screen savers
//! crowshell-saver --snapshot out.png aurora [width height seconds]
//! crowshell-saver --wallpaper luna 3840 2160 out.jpg   # the picture of a theme
//! ```
//!
//! The arguments are those of any screen saver:
//! <https://learn.microsoft.com/en-us/windows/win32/lwef/screen-saver-library>

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
extern crate crow_win32;

mod bubbles;
mod math;
mod photos;
mod pipes;
mod ribbons;
mod stars;
mod styles;
mod text;
mod wallpapers;

use std::cell::Cell;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crow_config::saver::{STYLES, Saver};
use crow_render::stage::{Gpu, Stage};
use crow_render::{Pixels, Renderer};
use crow_win32::monitor;
use crow_win32::msg::{self, *};
use crow_win32::power::{self, DisplayWatch};
use crow_win32::{
    Hwnd, Msg, PxRect, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, capture,
    com, console, dpi, filesapp, input,
};

use styles::{Style, World};

const CLASS: &str = "CrowShell.Saver";
/// How far the mouse has to move to end it, in pixels: tables shake.
const SHAKE: i32 = 8;

/// What the windows know of each other.
#[derive(Default)]
struct Shared {
    /// The display is off.
    dark: Cell<bool>,
    /// Where the mouse was when it began.
    mouse: Cell<Option<(i32, i32)>>,
}

struct App {
    shared: Rc<Shared>,
    /// In a window of another program's: keys and the mouse are not its own.
    preview: bool,
}

impl WindowHandler for App {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            WM_ERASEBKGND => return Some(1),
            WM_PAINT => {
                win.paint(|| ());
                return Some(0);
            }
            WM_DESTROY => {
                msg::post_quit(0);
                return Some(0);
            }
            _ if self.preview => return None,
            WM_SETCURSOR => {
                input::set_pointer(input::Pointer::Hidden);
                return Some(1);
            }
            WM_MOUSEMOVE => {
                let now = monitor::cursor()?;
                let before = self.shared.mouse.get().unwrap_or(now);
                self.shared.mouse.set(Some(before));
                let far = (now.0 - before.0).abs().max((now.1 - before.1).abs());
                if far > SHAKE {
                    msg::post_quit(0);
                }
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL | WM_KEYDOWN
            | WM_SYSKEYDOWN => msg::post_quit(0),
            WM_ACTIVATEAPP if m.wparam == 0 => msg::post_quit(0),
            // Not another one on top of it.
            WM_SYSCOMMAND if m.wparam & 0xFFF0 == SC_SCREENSAVE => return Some(0),
            WM_POWERBROADCAST => {
                if let Some(on) = power::display_on(&m) {
                    self.shared.dark.set(!on);
                }
            }
            _ => return None,
        }
        Some(0)
    }
}

/// A display with what is drawn on it.
struct Screen {
    window: Window,
    stage: Stage,
    style: Box<dyn Style>,
}

fn window(class: &WindowClass, kind: WindowKind, app: App) -> crow_win32::Result<Window> {
    let opts = WindowOptions {
        title: "Screen saver".into(),
        kind,
        width_dips: 100.0,
        height_dips: 100.0,
        no_redirection_bitmap: false,
    };
    Window::create(class, &opts, Box::new(app))
}

fn pixels(r: PxRect) -> Option<Pixels> {
    let b = capture::screen(r)?;
    Some(Pixels {
        width: b.width,
        height: b.height,
        data: b.data,
    })
}

/// Another number each time.
fn chance() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(1, |d| d.as_nanos() as u64)
}

/// Covers every display.
fn run(saver: &Saver) -> crow_win32::Result<()> {
    if Hwnd::find_by_class(CLASS).is_some() || monitor::test_area().is_ok_and(|a| a.is_some()) {
        return Ok(());
    }
    let class = WindowClass::register(CLASS)?;
    let shared = Rc::new(Shared::default());
    let gpu = Gpu::new()?;
    let renderer = Renderer::new()?;
    let seed = chance();
    let mut screens = Vec::new();
    let mut all = monitor::all();
    all.sort_by_key(|(_, primary)| !primary);
    // Taken before any window is shown.
    let behind: Vec<_> = all
        .iter()
        .map(|(m, _)| match saver.style.as_str() {
            "bubbles" if saver.desktop => pixels(m.monitor),
            _ => None,
        })
        .collect();
    for (i, ((m, _), behind)) in all.iter().zip(behind).enumerate() {
        let app = App {
            shared: shared.clone(),
            preview: false,
        };
        let window = window(&class, WindowKind::Popup, app)?;
        let (w, r) = (window.win(), m.monitor);
        w.set_rect_px(r.left, r.top, r.right, r.bottom);
        let mut stage = Stage::window(&gpu, w, styles::scale(&saver.style))?;
        let mut style = styles::make(&World {
            gpu: &gpu,
            renderer: &renderer,
            saver,
            seed: seed + i as u64,
            size: stage.size(),
            behind,
        })?;
        style.frame(&mut stage, 0.0, 0.0);
        stage.show(0)?;
        screens.push(Screen {
            window,
            stage,
            style,
        });
    }
    shared.mouse.set(monitor::cursor());
    for s in screens.iter().skip(1) {
        s.window.show();
    }
    let first = screens.first().map(|s| s.window.win());
    let _watch = first.and_then(|w| {
        w.show_and_activate();
        DisplayWatch::start(w).ok()
    });
    animate(saver, &shared, &mut screens, true)
}

/// Somebody is back, whether the windows hear of it or not: they don't hear keys when another
/// window has the keyboard (Windows may not let the saver have it), nor the mouse over one
/// that is above all others. From where the mouse was and is, whether a window of ours is in
/// front, how long ago the last input was, and how long the saver runs.
fn is_back(
    (was, now): (Option<(i32, i32)>, Option<(i32, i32)>),
    in_front: bool,
    idle: Option<Duration>,
    runs: Duration,
) -> bool {
    let far = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs().max((a.1 - b.1).abs()) > SHAKE;
    // What started it may have been a key.
    let start = Duration::from_secs(1);
    let moved = was.zip(now).is_some_and(|(a, b)| far(a, b));
    let typed = idle.is_some_and(|i| i + start < runs);
    moved || (!in_front && typed)
}

/// In a window of another program's.
fn preview(saver: &Saver, parent: isize) -> crow_win32::Result<()> {
    let parent = Hwnd::from_isize(parent);
    let Some(r) = parent.rect() else {
        return Ok(());
    };
    let class = WindowClass::register(CLASS)?;
    let shared = Rc::new(Shared::default());
    let app = App {
        shared: shared.clone(),
        preview: true,
    };
    let window = window(&class, WindowKind::Child { parent }, app)?;
    let w = window.win();
    w.set_rect_px(0, 0, r.width(), r.height());
    let gpu = Gpu::new()?;
    let stage = Stage::window(&gpu, w, 1.0)?;
    let style = styles::make(&World {
        gpu: &gpu,
        renderer: &Renderer::new()?,
        saver,
        seed: chance(),
        size: stage.size(),
        behind: None,
    })?;
    window.show();
    let mut one = [Screen {
        window,
        stage,
        style,
    }];
    animate(saver, &shared, &mut one, false)
}

/// Draws one frame after the other until the program is told to quit, or (`covers`: it is
/// over everything) somebody is back.
fn animate(
    saver: &Saver,
    shared: &Shared,
    screens: &mut [Screen],
    covers: bool,
) -> crow_win32::Result<()> {
    let limit = Duration::from_secs_f32(1.0 / saver.frames.max(1) as f32);
    // Every how many-th refresh of the display.
    let rate = monitor::refresh_rate();
    let every = (rate as f32 / saver.frames as f32).round().clamp(1.0, 4.0) as u32;
    let started = Instant::now();
    let mut last = started;
    loop {
        if msg::handle_waiting().is_some() {
            return Ok(());
        }
        let mut in_front = true;
        if covers {
            let owner = crow_win32::hwnd::foreground().and_then(Hwnd::process_id);
            in_front = owner == Some(std::process::id());
            let mouse = (shared.mouse.get(), monitor::cursor());
            if is_back(mouse, in_front, input::idle(), started.elapsed()) {
                return Ok(());
            }
        }
        if shared.dark.get() || (saver.style == "blank" && last != started) {
            match in_front {
                true => msg::wait(),
                // Nobody tells when there is something to hear.
                false => std::thread::sleep(Duration::from_millis(200)),
            }
            last = Instant::now();
            continue;
        }
        let now = Instant::now();
        // After a while away (the display was off) it goes on where it was.
        let dt = (now - last).as_secs_f32().min(0.1);
        last = now;
        for (i, s) in screens.iter_mut().enumerate() {
            s.style
                .frame(&mut s.stage, (now - started).as_secs_f32(), dt);
            s.stage.show(if i == 0 { every } else { 0 })?;
        }
        // The display's own rhythm, unless there is none (it cannot be seen).
        let spent = now.elapsed();
        if spent < limit.mul_f32(0.6) {
            std::thread::sleep(limit - spent);
        }
    }
}

/// Draws a style into a PNG as it looks after so many seconds, for design review and as the
/// pictures in Settings.
fn snapshot(saver: &Saver, path: &str, size: (u32, u32), seconds: f32) -> crow_win32::Result<()> {
    let gpu = Gpu::new()?;
    let renderer = Renderer::new()?;
    let mut stage = Stage::picture(&gpu, size)?;
    let mut style = styles::make(&World {
        gpu: &gpu,
        renderer: &renderer,
        saver,
        seed: 7,
        size,
        behind: None,
    })?;
    const DT: f32 = 1.0 / 30.0;
    let frames = (seconds / DT).max(1.0) as usize;
    // What is drawn every time anew needs only a few to be seen; the others need all.
    let mut t = 0.0;
    for _ in 0..frames {
        t += DT;
        if saver.style == "photos" {
            std::thread::sleep(Duration::from_millis(10));
        }
        style.frame(&mut stage, t, DT);
    }
    renderer.save(&stage.pixels()?, path)
}

/// The number in "/p 1234", "/p:1234".
fn window_of(args: &[String]) -> Option<isize> {
    let first = args.first()?;
    let digits = match first.split_once(':') {
        Some((_, n)) => n,
        None => args.get(1)?,
    };
    digits.trim().parse().ok()
}

fn main() -> ExitCode {
    console::attach_parent();
    if let Err(e) = dpi::enable_per_monitor_v2() {
        eprintln!("per-monitor DPI awareness not set: {e}");
    }
    let _com = com::init_sta().ok();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut saver = Saver::load();
    if let Some(i) = args.iter().position(|a| a == "--style") {
        let style = args.get(i + 1).cloned().unwrap_or_default();
        if STYLES.iter().any(|(id, _)| *id == style) {
            saver.style = style;
        }
        args.drain(i..(i + 2).min(args.len()));
    }
    let first = args.first().map(|a| a.to_lowercase()).unwrap_or_default();
    let result = match first.as_str() {
        a if a.starts_with("/s") || a.starts_with("-s") => {
            // A battery that runs out is no place for fireworks.
            if power::status().saver {
                saver.style = "blank".into();
            }
            run(&saver)
        }
        a if a.starts_with("/p") => match window_of(&args) {
            Some(h) => preview(&saver, h),
            None => Ok(()),
        },
        "--snapshot" if args.len() >= 3 => {
            let number = |i: usize, or: f32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(or);
            saver.style = args[2].clone();
            if saver.folder.is_empty() {
                // Pictures anybody may see.
                saver.folder = crow_win32::startup::expand_env(r"%SystemRoot%\Web\Wallpaper");
            }
            let size = (number(3, 1280.0) as u32, number(4, 720.0) as u32);
            snapshot(&saver, &args[1], size, number(5, 12.0))
        }
        "--wallpaper" if args.len() == 5 => {
            let size = |i: usize| args[i].parse().unwrap_or(1920).clamp(16, 8192);
            match wallpapers::write(&args[1], (size(2), size(3)), &args[4]) {
                Ok(false) => return ExitCode::from(2),
                r => r.map(drop),
            }
        }
        // "/c", "/c:<window>" or nothing: how it is set up.
        _ => {
            if let Some(exe) = filesapp::companion("crowshell-settings.exe") {
                let _ = std::process::Command::new(exe).arg("screensaver").spawn();
            }
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_ends_when_somebody_is_back() {
        let s = Duration::from_secs;
        let at = |x| Some((x, 500));
        let still = (at(100), at(104));
        // Nothing happens, or a table shakes.
        assert!(!is_back(still, true, Some(s(60)), s(50)));
        assert!(!is_back(still, true, Some(s(0)), s(50)));
        assert!(!is_back((None, at(1)), true, None, s(50)));
        // The mouse, also over another's window.
        assert!(is_back((at(100), at(130)), true, Some(s(0)), s(1)));
        // A key, when another window hears it; not the one that started it.
        assert!(is_back(still, false, Some(s(2)), s(50)));
        assert!(!is_back(still, false, Some(s(50)), s(50)));
        assert!(!is_back(still, false, Some(s(300)), s(50)));
        assert!(!is_back(
            still,
            false,
            Some(s(0)),
            Duration::from_millis(700)
        ));
    }

    #[test]
    fn reads_thewindow() {
        let a = |s: &str| window_of(&s.split(' ').map(String::from).collect::<Vec<_>>());
        assert_eq!(a("/p 123"), Some(123));
        assert_eq!(a("/P:77"), Some(77));
        assert_eq!(a("/p"), None);
    }

    #[test]
    fn every_style_draws() {
        let gpu = Gpu::new().unwrap();
        let renderer = Renderer::new().unwrap();
        for (style, _) in STYLES {
            let saver = Saver {
                style: style.into(),
                clock: false,
                folder: r"Q:\none".into(),
                ..Default::default()
            };
            let mut stage = Stage::picture(&gpu, (160, 90)).unwrap();
            let world = World {
                gpu: &gpu,
                renderer: &renderer,
                saver: &saver,
                seed: 5,
                size: (160, 90),
                behind: None,
            };
            let mut s = styles::make(&world).unwrap();
            for i in 1..60 {
                s.frame(&mut stage, i as f32 * 0.05, 0.05);
            }
            let p = stage.pixels().unwrap();
            let lit = p
                .data
                .chunks(4)
                .filter(|p| p[0] > 24 || p[1] > 24 || p[2] > 24);
            let dark = ["blank", "photos"].contains(&style);
            assert_eq!(lit.count() > 10, !dark, "{style}");
        }
    }
}
